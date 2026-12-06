"""T3 provider boundary: real SDP supplied by the local Rust media remote."""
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
import exec_provider
import tools_provider

answers = queue.Queue()
transcript_input, transcript_output = socket.socketpair()
transcript_count = 0
observed = {'calls': [], 'sidebands': 0, 'external': 0}
startup_refresh = None
call_voices = []
output_lock = threading.Lock()
delegation = None
manual_cases = {}
session = None
turn_taking = None
TURN_KEYS = ('turn_detection', 'interrupt_response', 'create_response', 'eagerness', 'noise_reduction')


class BrowserTurn(tools_provider.DelegateSpeed):
    """One scripted runner answer for the paired screen journey."""

    def __init__(self, prompt):
        super().__init__()
        self.identity = 'browser-turn'
        self.prompt = prompt
        self.reply = 'Hello.'
        self.declared = []

    def respond(self, body):
        assert body['model'] == 'gpt-5.4'
        assert any(self.prompt in content.get('text', '')
                   for item in body['input'] if item.get('role') == 'user'
                   for content in item['content']), 'browser handoff did not reach the runner'
        self.declared = [tool['name'] for tool in body['tools']]
        assert not any(item.get('type') == 'function_call_output' for item in body['input'])
        return super().respond(body)


def turn_paths(value, path=''):
    """Paths of the call session's turn-taking settings, wherever they sit."""
    found = []
    if isinstance(value, dict):
        for key, inner in value.items():
            here = f'{path}.{key}' if path else key
            found += [here] if key in TURN_KEYS else turn_paths(inner, here)
    elif isinstance(value, list):
        for index, inner in enumerate(value):
            found += turn_paths(inner, f'{path}[{index}]')
    return found


def emit(value):
    with output_lock:
        print(json.dumps(value), flush=True)


def frame(connection, value):
    data = json.dumps(value).encode()
    header = bytes([129, len(data)]) if len(data) < 126 else bytes([129, 126]) + struct.pack('!H', len(data))
    connection.sendall(header + data)


def observe_append(connection, value):
    identity = value['delegation_item_id']
    case = manual_cases.get(identity) if manual_cases else delegation
    try:
        assert case is not None, 'append for unknown delegation'
        with case.lock:
            case.append(value)
    except AssertionError as error:
        emit({'failure': str(error), 'delegation': identity})
        return
    if manual_cases:
        emit({'append': identity})
    elif isinstance(case, BrowserTurn):
        emit({'append': identity, 'tools': case.declared, 'content': value['content']})
    else:
        connection.transcripts(case.reply)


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

    def model_response(self, body):
        identity = delegation.identity
        try:
            case = delegation
            if manual_cases:
                identity = tools_provider.model_identity(body)
                case = manual_cases.get(identity)
                assert case is not None, 'model request for unknown delegation'
            try:
                data = case.accept_model(body)
            except tools_provider.Reserved as error:
                # The live backend's refusal, before any model output.
                emit({'reserved': error.name, 'model': body['model']})
                self.respond(400, json.dumps({'error': {'message': str(error)}}).encode())
                return
            held = isinstance(case, tools_provider.EndCall) and len(case.models) == 2
            if case.release is not None:
                if isinstance(case, tools_provider.SettingsTurn):
                    emit({'held': case.identity})
                assert case.release.wait(timeout=20), 'interrupted model release deadline'
            elif held:
                # The bridge's interrupt closes this stream before release.
                case.held.wait(timeout=20)
            elif case.exhausted:
                emit({'model_started': True})
        except AssertionError as error:
            emit({'failure': str(error), 'delegation': identity})
            self.respond(400, b'{"error":{"message":"fixture contract mismatch"}}')
            return
        try:
            self.respond(200, data, 'text/event-stream')
        except OSError:
            # The interrupted pin can close its HTTP stream before release.
            if case.release is None and not held:
                raise

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get('Content-Length', 0))))
        if self.path == '/v1/alpha/search' and isinstance(delegation, tools_provider.PageOpen):
            try:
                with delegation.lock:
                    reply = delegation.search(body)
            except AssertionError as error:
                emit({'failure': str(error), 'delegation': delegation.identity})
                self.respond(400, b'{}')
                return
            self.respond(200, json.dumps(reply).encode())
            return
        if self.path == '/skills-mcp' and isinstance(delegation, tools_provider.RunnerSkills):
            code, reply = delegation.mcp_response(body)
            self.respond(code, b'' if reply is None else json.dumps(reply).encode())
            return
        if self.path == '/v1/responses' and delegation is not None:
            self.model_response(body)
            return
        if self.path == '/token':
            assert body['grant_type'] == 'refresh_token'
            assert body['refresh_token'] == 'synthetic-refresh'
            observed['refreshes'] = observed.get('refreshes', 0) + 1
            self.close_connection = True
            if startup_refresh is None:
                self.respond(401, b'{"error":{"code":"refresh_token_expired"}}')
            else:
                self.respond(200, json.dumps(startup_refresh).encode())
            return
        if not self.path.startswith('/backend-api/codex/realtime/calls?'):
            observed['external'] += 1
            self.respond(403, b'{}')
            return
        global session, turn_taking
        session = {key: body['session'].get(key) for key in ('instructions', 'initial_items')}
        turn_taking = {
            'paths': turn_paths(body['session']),
            'audio': sorted(body['session'].get('audio', {})),
        }
        call_voices.append(body['session'].get('audio', {}).get('output', {}).get('voice'))
        observed['calls'].append({
            'path': self.path, 'model': body['session']['model'],
            'alpha': self.headers.get('OpenAI-Alpha'),
        })
        emit({'offer': body['sdp']})
        self.respond(201, answers.get(timeout=20).encode(), 'application/sdp', '/v1/live/rtc_local')

    def do_GET(self):
        if self.path != '/v1/live/rtc_local':
            observed['external'] += 1
            self.respond(403, b'{}')
            return
        observed['sidebands'] += 1
        key = self.headers['Sec-WebSocket-Key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
        self.send_response(101)
        self.send_header('Upgrade', 'websocket')
        self.send_header('Connection', 'Upgrade')
        self.send_header('Sec-WebSocket-Accept', base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.end_headers()
        frame(self.connection, {'type': 'session.started', 'session': {'id': 'local-media'}})
        global transcript_count
        try:
            while True:
                readable, _, _ = select.select([self.connection, transcript_input], [], [], 20)
                if not readable:
                    raise AssertionError('sideband control deadline')
                if self.connection in readable:
                    opcode, data = tools_provider.read_frame(self.connection)
                    if opcode == 8:
                        break
                    if opcode == 1 and delegation is not None:
                        value = json.loads(data)
                        if value.get('type') == 'delegation.context.append':
                            observe_append(self, value)
                if transcript_input in readable:
                    signal = transcript_input.recv(1)
                    if signal == b'r':
                        self.transcripts(delegation.reply)
                    elif delegation is None:
                        assert signal == b't'
                        self.transcripts('echo-ok')
                    else:
                        assert signal == b't'
                        frame(self.connection, delegation.begin())
                    transcript_count += 1
        except (OSError, EOFError):
            pass
        finally:
            if manual_cases:
                emit({'sideband_closed': True})
        self.close_connection = True

    def transcripts(self, reply):
        for role, text in [('user', 'ping'), ('assistant', reply)]:
            kind = 'input' if role == 'user' else 'output'
            frame(self.connection, {'type': kind + '_transcript.added', 'item': {'text': text}})
            frame(self.connection, {'type': 'turn.done', 'turn': {'role': role, 'transcript': text}})


server = http.server.ThreadingHTTPServer(('127.0.0.1', int(os.environ.get('ECHO_PINNED_MEDIA_PORT', '0'))), Handler)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
emit({'origin': f'http://127.0.0.1:{server.server_port}'})
try:
    for line in sys.stdin:
        command = json.loads(line)
        if 'answer' in command:
            answers.put(command['answer'])
        elif 'startup_refresh' in command:
            startup_refresh = command['startup_refresh']
            emit({'startup_refresh': 'ready'})
        elif 'tools' in command:
            identity = command.get('identity')
            assert delegation is None or (identity and identity not in manual_cases)
            history = [] if delegation is None else delegation.history + delegation.outputs
            if 'native_extras' in command:
                delegation = tools_provider.NativeExtras(command['tools'], command['native_extras'])
                continue
            if 'exec_sandbox' in command:
                delegation = exec_provider.ExecSandbox(command['tools'], command['exec_sandbox'])
                continue
            if command.get('page_open'):
                delegation = tools_provider.PageOpen(command['tools'], command['model'], command['web_search'])
                continue
            delegation = tools_provider.Delegation(
                command['tools'], command['negative'], command.get('exhausted', False),
                command.get('model', 'gpt-5.4'), command.get('web_search', 'live'), identity, history)
            if identity:
                manual_cases[identity] = delegation
                emit({'initialized': identity})
        elif 'runner_skills' in command:
            assert delegation is None
            delegation = tools_provider.RunnerSkills(
                command['runner_skills'], command['skills_enabled'], command.get('skills_mcp'))
            manual_cases[delegation.identity] = delegation
            emit({'initialized': delegation.identity})
        elif 'end_call' in command:
            assert delegation is None
            delegation = tools_provider.EndCall(command['end_call'])
            manual_cases[delegation.identity] = delegation
            emit({'initialized': delegation.identity})
        elif command == {'settings_turn': True}:
            assert delegation is None
            delegation = tools_provider.SettingsTurn()
            manual_cases[delegation.identity] = delegation
            emit({'initialized': delegation.identity})
        elif command == {'delegate_speed': True}:
            assert delegation is None
            delegation = tools_provider.DelegateSpeed()
            manual_cases[delegation.identity] = delegation
            emit({'initialized': delegation.identity})
        elif 'browser_turn' in command:
            assert delegation is None
            delegation = BrowserTurn(command['browser_turn'])
            transcript_output.sendall(b't')
        elif command == {'release_end': True}:
            delegation.held.set()
            emit({'models': len(delegation.models)})
        elif command == {'transcripts': True}:
            transcript_output.sendall(b't')
        elif 'browser_reply' in command:
            assert isinstance(delegation, BrowserTurn) and delegation.appends == [delegation.identity]
            transcript_output.sendall(b'r')
        elif command == {'transcript_count': True}:
            emit({'transcripts': transcript_count})
        elif command == {'append_receipts': True}:
            emit({'append_receipts': delegation.append_receipts})
        elif command == {'session': True}:
            emit({'session': session})
        elif command == {'turn_taking': True}:
            emit({'turn_taking': turn_taking})
        elif command == {'call_voices': True}:
            emit({'call_voices': call_voices})
        elif 'release_model' in command:
            identity = command['release_model']
            case = manual_cases[identity]
            case.release_model()
            emit({'released': identity, 'ingress': case.ingress})
        elif 'snapshot' in command:
            selection = command['snapshot']
            case = delegation if selection is True else manual_cases[selection]
            if case is None:
                emit(observed)
            else:
                with case.lock:
                    emit({**observed, **case.snapshot()})
        else:
            raise AssertionError('unknown fixture command')
finally:
    server.shutdown()
    server.server_close()
    transcript_input.close()
    transcript_output.close()
