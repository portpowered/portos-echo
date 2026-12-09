"""T3 provider for a realtime (v2) call: the Platform call route, its sideband and one runner turn.

The pinned server creates the call with a multipart POST to /v1/realtime/calls and
joins it at /v1/realtime?call_id=. The user's turn is scripted as the Realtime API
sends it: speech start, an image item another client added (and deleted), the input
transcript and a background_agent call. The runner calls the saved connection's MCP
tool, then the bridge's tool, and answers with both results; the handoff's completion
asks for a response, which is spoken back. A `developer` item is refused with an error
event, as the Realtime API does; message roles are recorded.
"""
import base64
import hashlib
import http.server
import json
import os
import queue
import select
import socket
import struct
import sys
import threading
import tools_provider

REQUEST = 'Call realtime_probe with text vision and report the result.'
REPLY = 'probe result: vision seen; connection: mcp seen'
CALL = 'rtc_local'
SIDEBAND = '/v1/realtime?call_id=' + CALL

answers = queue.Queue()
turn_input, turn_output = socket.socketpair()
output_lock = threading.Lock()
observed = {'calls': [], 'sidebands': [], 'external': 0}
sent = {'types': [], 'outputs': [], 'texts': [], 'roles': [], 'handback': False, 'runner': []}


def emit(value):
    with output_lock:
        print(json.dumps(value), flush=True)


def frame(connection, value):
    data = json.dumps(value).encode()
    if len(data) < 126:
        header = bytes([129, len(data)])
    elif len(data) < 65536:
        header = bytes([129, 126]) + struct.pack('!H', len(data))
    else:
        header = bytes([129, 127]) + struct.pack('!Q', len(data))
    connection.sendall(header + data)


def multipart(content_type, body):
    """The named parts of the call's form: the offer SDP and the session JSON."""
    boundary = content_type.split('boundary=', 1)[1].strip('"').encode()
    parts = {}
    for part in body.split(b'--' + boundary)[1:-1]:
        head, _, data = part[2:-2].partition(b'\r\n\r\n')
        name = head.decode().split('name="', 1)[1].split('"', 1)[0]
        parts[name] = data.decode()
    return parts


def listing(body):
    """Every declared tool name by namespace; top-level tools sit under ''."""
    blocks = [entry for item in body['input'] for entry in item.get('tools', [])] + body.get('tools', [])
    names = {}
    for entry in blocks:
        namespace, tools = (entry.get('name', ''), entry['tools']) if 'tools' in entry else ('', [entry])
        names.setdefault(namespace, []).extend(tool['name'] for tool in tools if 'name' in tool)
    return names


def runner(body):
    """The delegated turn: the connection's echo tool, the bridge's tool, then the answer."""
    texts = [content.get('text', '') for item in body['input'] if item.get('role') == 'user'
             for content in item.get('content', [])]
    assert any(REQUEST in text for text in texts), 'handoff did not reach the runner'
    names = listing(body)
    assert 'realtime_probe' in [name for tools in names.values() for name in tools], 'the bridge tool was not declared'
    connection = [(space, name) for space, tools in names.items() if space.startswith('mcp__')
                  for name in tools if name.endswith('echo')]
    assert connection, 'the connection tool was not declared'
    outputs = [item for item in body['input'] if item.get('type') == 'function_call_output']
    index = len(sent['runner'])
    assert index < 3, 'unexpected model retry'
    assert [output['call_id'] for output in outputs] == ['mcp-call', 'probe-call'][:index], 'tool identity mismatch'
    if index == 0:
        namespace, name = connection[0]
        item = {'type': 'function_call', 'id': 'fc-mcp', 'call_id': 'mcp-call', 'namespace': namespace,
                'name': name, 'arguments': '{"text":"mcp seen"}', 'status': 'completed'}
    elif index == 1:
        assert 'mcp seen' in json.dumps(outputs[0]['output']), 'the connection tool result did not reach the runner'
        item = {'type': 'function_call', 'id': 'fc-probe', 'call_id': 'probe-call', 'name': 'realtime_probe',
                'arguments': '{"text":"vision"}', 'status': 'completed'}
    else:
        assert 'vision seen' in json.dumps(outputs[1]['output']), 'the bridge tool result did not reach the runner'
        item = {'type': 'message', 'id': 'msg-probe', 'role': 'assistant', 'status': 'completed',
                'content': [{'type': 'output_text', 'text': REPLY, 'annotations': []}]}
    sent['runner'].append(len(outputs))
    return tools_provider.stream(f'runner-{index}', [item])


def user_turn(connection):
    frame(connection, {'type': 'input_audio_buffer.speech_started', 'item_id': 'item_user', 'audio_start_ms': 0})
    # Another client's image item: the pinned server must neither relay nor trip on it.
    frame(connection, {'type': 'conversation.item.added', 'previous_item_id': None, 'item': {
        'id': 'vis_1', 'type': 'message', 'role': 'user', 'status': 'completed',
        'content': [{'type': 'input_image', 'image_url': 'data:image/jpeg;base64,AAAA'}]}})
    frame(connection, {'type': 'conversation.item.deleted', 'item_id': 'vis_1'})
    frame(connection, {'type': 'conversation.item.input_audio_transcription.delta', 'item_id': 'item_user',
                       'content_index': 0, 'delta': REQUEST})
    frame(connection, {'type': 'conversation.item.input_audio_transcription.completed', 'item_id': 'item_user',
                       'content_index': 0, 'transcript': REQUEST})
    frame(connection, {'type': 'response.created', 'response': {'id': 'resp_handoff'}})
    frame(connection, {'type': 'conversation.item.done', 'item': {
        'id': 'item_handoff', 'type': 'function_call', 'name': 'background_agent', 'call_id': 'call_bg',
        'arguments': json.dumps({'prompt': REQUEST})}})
    frame(connection, {'type': 'response.done', 'response': {'id': 'resp_handoff'}})


def spoken(connection, value):
    """What the pinned server sends after the handoff; a response request is answered aloud."""
    kind = value.get('type')
    item = value.get('item', {})
    sent['types'].append(kind + (':' + item['type'] if 'type' in item else ''))
    if kind == 'conversation.item.create' and item.get('type') == 'function_call_output':
        sent['outputs'].append(item['call_id'])
    texts = [part.get('text', '') for part in item.get('content', [])]
    sent['texts'] += texts
    if kind == 'conversation.item.create' and item.get('type') == 'message':
        sent['roles'].append(item.get('role'))
        if item.get('role') == 'developer':
            frame(connection, {'type': 'error', 'error': {
                'type': 'invalid_request_error', 'code': 'invalid_value', 'param': 'item.role',
                'message': "Invalid value: 'developer'. Supported values are: 'system', 'user', and 'assistant'."}})
            return
    if kind == 'conversation.item.create' and any(REPLY in text for text in texts):
        sent['handback'] = True
    if kind == 'response.create':
        text = REPLY if sent['handback'] else 'no handback'
        frame(connection, {'type': 'response.created', 'response': {'id': 'resp_reply'}})
        frame(connection, {'type': 'response.output_audio_transcript.delta', 'item_id': 'item_reply', 'delta': text})
        frame(connection, {'type': 'response.output_audio_transcript.done', 'item_id': 'item_reply', 'transcript': text})
        frame(connection, {'type': 'response.done', 'response': {'id': 'resp_reply'}})


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *args):
        pass

    def respond(self, code, data, kind='application/json', location=None):
        self.send_response(code)
        self.send_header('Content-Type', kind)
        self.send_header('Content-Length', str(len(data)))
        if location:
            self.send_header('Location', location)
        self.end_headers()
        self.wfile.write(data)
        self.wfile.flush()

    def do_CONNECT(self):
        observed['external'] += 1
        self.respond(403, b'{}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        if self.path == '/v1/responses':
            try:
                data = runner(json.loads(body))
            except AssertionError as error:
                emit({'failure': str(error)})
                self.respond(400, b'{"error":{"message":"fixture contract mismatch"}}')
                return
            self.respond(200, data, 'text/event-stream')
            return
        if self.path != '/v1/realtime/calls':
            observed['external'] += 1
            self.respond(403, b'{}')
            return
        content_type = self.headers.get('Content-Type', '')
        parts = multipart(content_type, body)
        session = json.loads(parts['session'])
        observed['calls'].append({
            'path': self.path, 'form': content_type.split(';', 1)[0], 'model': session.get('model'),
            'voice': session.get('audio', {}).get('output', {}).get('voice'),
            'effort': session.get('reasoning', {}).get('effort'),
            'instructions': session.get('instructions'), 'alpha': self.headers.get('OpenAI-Alpha'),
            'tools': [tool.get('name') for tool in session.get('tools', [])],
        })
        emit({'offer': parts['sdp']})
        self.respond(201, answers.get(timeout=20).encode(), 'application/sdp', '/v1/realtime/calls/' + CALL)

    def do_GET(self):
        if self.path != SIDEBAND:
            observed['external'] += 1
            self.respond(403, b'{}')
            return
        observed['sidebands'].append(self.path)
        key = self.headers['Sec-WebSocket-Key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
        self.send_response(101)
        self.send_header('Upgrade', 'websocket')
        self.send_header('Connection', 'Upgrade')
        self.send_header('Sec-WebSocket-Accept', base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.end_headers()
        frame(self.connection, {'type': 'session.created', 'session': {'id': 'sess_local', 'type': 'realtime'}})
        frame(self.connection, {'type': 'session.updated', 'session': {'id': 'sess_local', 'type': 'realtime'}})
        try:
            while True:
                readable, _, _ = select.select([self.connection, turn_input], [], [], 20)
                if not readable:
                    raise AssertionError('sideband control deadline')
                if self.connection in readable:
                    opcode, data = tools_provider.read_frame(self.connection)
                    if opcode == 8:
                        break
                    if opcode == 1:
                        spoken(self.connection, json.loads(data))
                if turn_input in readable:
                    assert turn_input.recv(1) == b't'
                    user_turn(self.connection)
        except (OSError, EOFError):
            pass
        self.close_connection = True


server = http.server.ThreadingHTTPServer(('127.0.0.1', int(os.environ.get('ECHO_PINNED_MEDIA_PORT', '0'))), Handler)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
emit({'origin': f'http://127.0.0.1:{server.server_port}'})
try:
    for line in sys.stdin:
        command = json.loads(line)
        if 'answer' in command:
            answers.put(command['answer'])
        elif command == {'transcripts': True}:
            turn_output.sendall(b't')
        elif command == {'snapshot': True}:
            emit({**observed, **sent})
        else:
            raise AssertionError('unknown fixture command')
finally:
    server.shutdown()
    server.server_close()
    turn_input.close()
    turn_output.close()
