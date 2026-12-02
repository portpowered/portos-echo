"""Terminate local TLS for the existing OAuth and WebSocket fakes."""

import select
import socket
import ssl
import sys
from threading import Thread


def relay(peer):
    try:
        with context.wrap_socket(peer, server_side=True) as client:
            request = b""
            while b"\r\n\r\n" not in request:
                chunk = client.recv(4096)
                if not chunk or len(request) > 32768:
                    return
                request += chunk
            target = gateway if request.startswith(b"GET /devices/") else oauth
            with socket.create_connection(("127.0.0.1", target)) as backend:
                backend.sendall(request)
                while True:
                    readable = [client] if client.pending() else select.select([client, backend], [], [])[0]
                    for source in readable:
                        chunk = source.recv(8192)
                        if not chunk:
                            return
                        (backend if source is client else client).sendall(chunk)
    except OSError:
        peer.close()


context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain("portos.crt", "portos.pem")
with socket.create_server(("127.0.0.1", 0)) as listener:
    print(listener.getsockname()[1], flush=True)
    oauth, gateway = map(int, sys.stdin.readline().split())
    while True:
        peer, _ = listener.accept()
        Thread(target=relay, args=(peer,), daemon=True).start()
