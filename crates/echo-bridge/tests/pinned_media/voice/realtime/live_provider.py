"""T3 provider for a public Live API call: create, attach, one transcript and one hand-off.

The pinned server creates the session with a JSON POST to /v1/live/sessions and joins it at
/v1/live/sessions/{id}/attach. The user's words arrive as a transcript delta and the hand-off as a
delegation without any text, as OpenAI documents them. The runner's answer comes back as
commentary for that delegation and is spoken as an output transcript.
"""
import base64
import hashlib
import http.server
import json
import os
import queue
import select
import socket
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import tools_provider

REQUEST = 'Turn on the kitchen lamp.'
REPLY = 'The kitchen lamp is on.'
SESSION = 'live_local'
DELEGATION = 'item_local'
ATTACH = f'/v1/live/sessions/{SESSION}/attach'

answers = queue.Queue()
turn_input, turn_output = socket.socketpair()
observed = {'creates': [], 'attached': 0, 'runner': 0, 'spoken': [], 'other': [], 'external': 0}


def emit(value):
    print(json.dumps(value), flush=True)


def frame(connection, value):
    data = json.dumps(value).encode()
    size = bytes([len(data)]) if len(data) < 126 else b'\x7e' + len(data).to_bytes(2, 'big')
    connection.sendall(b'\x81' + size + data)


def user_turn(connection):
    frame(connection, {'type': 'session.input_transcript.delta', 'event_id': 'event_words', 'delta': REQUEST,
                       'start_ms': 0, 'end_ms': 900})
    frame(connection, {'type': 'session.delegation.created', 'event_id': 'event_delegation', 'offset_ms': 900,
                       'delegation': {'id': DELEGATION, 'target': 'client'}})


def appended(connection, value):
    if value['type'] != 'session.commentary.append':
        observed['other'].append(value['type'])
        return
    observed['spoken'].append([value['delegation_id'], value['content']])
    frame(connection, {'type': 'session.output_transcript.delta', 'event_id': 'event_reply',
                       'delta': value['content'], 'start_ms': 2000, 'end_ms': 2600})


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *args):
        pass

    def respond(self, code, data, kind='application/json'):
        self.send_response(code)
        self.send_header('Content-Type', kind)
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        self.wfile.flush()

    def refuse(self):
        observed['external'] += 1
        self.respond(403, b'{}')

    do_CONNECT = refuse

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get('Content-Length', 0))) or b'{}')
        if self.path == '/v1/responses':
            observed['runner'] += REQUEST in json.dumps(body['input'])
            self.respond(200, tools_provider.stream('runner', [{
                'type': 'message', 'id': 'msg-runner', 'role': 'assistant', 'status': 'completed',
                'content': [{'type': 'output_text', 'text': REPLY, 'annotations': []}]}]), 'text/event-stream')
        elif self.path == '/v1/live/sessions':
            offer = body['transport'].pop('sdp')
            observed['creates'].append({**body, 'alpha': self.headers.get('OpenAI-Alpha')})
            emit({'offer': offer})
            answer = {'session': {'id': SESSION}, 'transport': {'type': 'webrtc', 'sdp': answers.get(timeout=20)}}
            self.respond(201, json.dumps(answer).encode())
        else:
            self.refuse()

    def do_GET(self):
        if self.path != ATTACH:
            self.refuse()
            return
        observed['attached'] += 1
        key = self.headers['Sec-WebSocket-Key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
        self.send_response(101)
        self.send_header('Upgrade', 'websocket')
        self.send_header('Connection', 'Upgrade')
        self.send_header('Sec-WebSocket-Accept', base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.end_headers()
        self.close_connection = True
        frame(self.connection, {'type': 'session.started', 'event_id': 'event_start', 'session': {'id': SESSION}})
        try:
            while True:
                readable, _, _ = select.select([self.connection, turn_input], [], [], 20)
                assert readable, 'sideband control deadline'
                if self.connection in readable:
                    opcode, data = tools_provider.read_frame(self.connection)
                    if opcode == 8:
                        break
                    if opcode == 1:
                        appended(self.connection, json.loads(data))
                if turn_input in readable:
                    assert turn_input.recv(1) == b't'
                    user_turn(self.connection)
        except (OSError, EOFError):
            pass


server = http.server.ThreadingHTTPServer(('127.0.0.1', int(os.environ.get('ECHO_PINNED_MEDIA_PORT', '0'))), Handler)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
emit({'origin': f'http://127.0.0.1:{server.server_port}'})
for line in sys.stdin:
    command = json.loads(line)
    if 'answer' in command:
        answers.put(command['answer'])
    elif command == {'transcripts': True}:
        turn_output.sendall(b't')
    elif command == {'snapshot': True}:
        emit(observed)
    else:
        raise AssertionError('unknown fixture command')
server.shutdown()
server.server_close()
