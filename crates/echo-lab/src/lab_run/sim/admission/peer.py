"""Loopback Port OS command gateway, reply collector, and Wyoming peer."""
import base64
import hashlib
import http.server
import json
from pathlib import Path
import socketserver
import ssl
import struct
import subprocess
import sys
import threading
import urllib.parse


ROOT = Path(sys.argv[1])
DEVICE = sys.argv[2]
SCOPE = sys.argv[3]
NAMESPACE = "port1/systems/zero/capability-interfaces/assistant-session"
CONDITION = threading.Condition()
OUTPUT = threading.Lock()
REPORTS = []
REFRESH = "synthetic-initial-refresh"
ACCESS = None
ROTATIONS = 0
GATEWAY = None
PIPELINES = ENDS = OPEN = 0


def emit(event, **fields):
    with OUTPUT:
        print(json.dumps(dict(event=event, **fields)), flush=True)


class PortOs(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def reply(self, status, value):
        data = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/.well-known/oauth-protected-resource":
            self.reply(200, dict(resource=ORIGIN + "/mcp", authorization_servers=[ORIGIN]))
        elif self.path == "/.well-known/oauth-authorization-server":
            self.reply(200, dict(issuer=ORIGIN, token_endpoint=ORIGIN + "/token",
                                 device_authorization_endpoint=ORIGIN + "/device",
                                 registration_endpoint=ORIGIN + "/register",
                                 revocation_endpoint=ORIGIN + "/revoke",
                                 dpop_signing_alg_values_supported=["ES256"]))
        elif self.path == "/devices/admission-link" and self.authorized():
            self.upgrade()
        else:
            self.reply(404, {})

    def authorized(self):
        return ACCESS is not None and self.headers.get("Authorization") == f"Bearer {ACCESS}"

    def upgrade(self):
        global GATEWAY
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        accept = base64.b64encode(hashlib.sha1(key.encode(), usedforsecurity=False).digest()).decode()
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept)
        self.end_headers()
        self.close_connection = True
        with CONDITION:
            GATEWAY = self.connection
            CONDITION.notify_all()
        # Commands flow down this socket, while the bridge reports on /messages.
        try:
            while self.rfile.read(1):
                pass
        except OSError:
            pass
        finally:
            with CONDITION:
                GATEWAY = None
                CONDITION.notify_all()

    def do_POST(self):
        size = int(self.headers.get("Content-Length", 0))
        if not 0 < size <= 65536:
            return self.reply(400, {})
        data = self.rfile.read(size)
        if self.path == "/token":
            return self.rotate(urllib.parse.parse_qs(data.decode()))
        if self.path == "/mcp":
            return self.reply(200, {"jsonrpc": "2.0", "id": json.loads(data).get("id"),
                                    "result": {"tools": []}})
        if self.path != "/messages" or not self.authorized() or not self.headers.get("Idempotency-Key"):
            return self.reply(403, {})
        message = json.loads(data)
        self.reply(202, {})
        with CONDITION:
            REPORTS.append(message)
            CONDITION.notify_all()

    def rotate(self, form):
        global REFRESH, ACCESS, ROTATIONS
        audience = form.get("resource")
        with CONDITION:
            if (form.get("grant_type") != ["refresh_token"] or form.get("refresh_token") != [REFRESH]
                    or form.get("client_id") != ["admission-client"] or not self.headers.get("DPoP")
                    or audience not in ([ORIGIN], [ORIGIN + "/mcp"])):
                return self.reply(400, {"error": "invalid_grant"})
            ROTATIONS += 1
            REFRESH = f"synthetic-rotation-{ROTATIONS}"
            token = f"synthetic-access-{ROTATIONS}"
            if audience == [ORIGIN]:
                ACCESS = token
        self.reply(200, dict(access_token=token, refresh_token=REFRESH, token_type="Bearer",
                             expires_in=3600, scope=SCOPE))


FORMAT = {"rate": 16000, "width": 2, "channels": 1}


class Wyoming(socketserver.StreamRequestHandler):
    def send(self, kind, data=None):
        self.wfile.write(json.dumps(dict(type=kind, data=data, data_length=0, payload_length=0)).encode() + b"\n")

    def handle(self):
        global PIPELINES, ENDS, OPEN
        while line := self.rfile.readline(65536):
            frame = json.loads(line)
            self.rfile.read(frame.get("data_length", 0) + frame.get("payload_length", 0))
            kind, data = frame["type"], frame.get("data")
            if kind in ("describe", "run-satellite"):
                self.send("info", {"satellite": {"name": "synthetic"}})
            elif kind == "hassmic-start-run":
                request = data["requestId"]
                self.send("run-pipeline", dict(requestId=request, start_stage="asr", end_stage="tts",
                                               restart_on_end=False, wake_word_name="alexa"))
                self.send("audio-start", FORMAT)
                self.send("hassmic-mute", {"muted": False})
                # The later speaker report is an ordered wire acknowledgement.
                self.send("hassmic-speaker", {"volume": 37, "muted": False})
                with CONDITION:
                    PIPELINES += 1
                    OPEN += 1
                emit("capture.sent")
            elif kind == "hassmic-flush":
                self.send("played")
            elif kind == "hassmic-end":
                self.send("audio-stop")
                with CONDITION:
                    ENDS += 1
                    OPEN -= 1
                    CONDITION.notify_all()


def observed(name):
    return [report for report in REPORTS if report.get("header", {}).get("name") == name]


def ready():
    return (GATEWAY is not None and bool(observed("route-discovery-report"))
            and attribute("assistant-session", "state", "IDLE"))


def attribute(interface, name, value):
    return any(
        cell["namespace"].endswith("/" + interface) and cell["name"] == name
        and cell["value"]["value"] == value
        for report in observed("attribute-report")
        for item in report["payload"]["items"]
        for cell in item["attributes"]
    )


def issue(name, request, body):
    frame = json.dumps({"header": {"namespace": NAMESPACE, "name": name, "version": "1.0", "id": request},
                        "body": body, "context": {"deviceId": DEVICE}}).encode()
    GATEWAY.sendall(b"\x81\x7e" + struct.pack("!H", len(frame)) + frame)


def control(value):
    with CONDITION:
        action = value.get("action")
        if "remote_start" in value:
            wake = value["remote_start"]
            body = {"listen": False, "reason": "wake fixture", "initialText": wake["text"]}
            if "context" in wake:
                body["context"] = wake["context"]
            issue("start-session", "admission-start", body)
            emit("gateway.remote_sent")
        elif action == "ready":
            CONDITION.wait_for(ready)
            emit("gateway.ready")
        elif action == "start":
            issue("start-session", "admission-start", {"listen": True, "reason": "admission fixture"})
            CONDITION.wait_for(lambda: attribute("speaker", "volume", 37) or observed("error-dispatch"))
            if observed("error-dispatch"):
                emit("capture.refused")
            else:
                emit("capture.ready")
        elif action == "end":
            issue("end-session", "admission-end", {"sessionId": value["session_id"]})
        elif action == "started":
            CONDITION.wait_for(lambda: observed("start-session-response") or observed("error-dispatch"))
            emit("gateway.started", reports=final_replies())
        elif action == "ended":
            CONDITION.wait_for(lambda: observed("error-dispatch") or
                               (observed("end-session-response") and observed("session-ended") and ENDS > 0))
            emit("gateway.ended", reports=final_replies(), ended=observed("session-ended"),
                 pipelines=PIPELINES, ends=ENDS, open_runs=OPEN)
        elif action == "wake_ended":
            CONDITION.wait_for(lambda: observed("session-ended"))
            emit("gateway.wake_ended", reports=final_replies(), ended=observed("session-ended"), pipelines=PIPELINES)


def final_replies():
    return [report for report in REPORTS if "correlationToken" in report.get("context", {})]


def serve():
    global ORIGIN
    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
        "-noenc", "-days", "1", "-subj", "/CN=admission-fixture", "-addext",
        "subjectAltName=IP:127.0.0.1", "-addext", "basicConstraints=critical,CA:FALSE",
        "-addext", "extendedKeyUsage=serverAuth", "-keyout", ROOT / "endpoint.key",
        "-out", ROOT / "endpoint.crt",
    ], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    api = http.server.ThreadingHTTPServer(("127.0.0.1", 0), PortOs)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(ROOT / "endpoint.crt", ROOT / "endpoint.key")
    api.socket = context.wrap_socket(api.socket, server_side=True)
    ORIGIN = f"https://127.0.0.1:{api.server_port}"
    device = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Wyoming)
    device.daemon_threads = True
    for server in (api, device):
        threading.Thread(target=server.serve_forever, daemon=True).start()
    emit("peers.ready", origin=ORIGIN, wyoming_port=device.server_address[1])
    for line in sys.stdin:
        control(json.loads(line))


if __name__ == "__main__":
    serve()
