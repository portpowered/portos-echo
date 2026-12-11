"""Synthetic user JPEG, native Edit backend, and paired page request."""
import json
from urllib.parse import urlsplit

ANSWER = 'The edited photo is on the screen.'
SNAPSHOT = 'photo-history-fixture'
EDIT = 'photo-edit-fixture'
SCREEN = 'photo-screen-fixture'


def failure(error):
    return str(error) if isinstance(error, AssertionError) else f'fixture data shape: {type(error).__name__}'


def route(method, target):
    if method == 'CONNECT':
        host = target.partition(':')[0]
        return f'CONNECT {host}' if host in ('api.openai.com', 'chatgpt.com', 'auth.openai.com') else 'CONNECT other'
    return f'{method} {urlsplit(target).path}'


def account(path):
    path = urlsplit(path).path
    if path == '/v1/models':
        return {'object': 'list', 'data': []}
    if path.startswith('/backend-api/wham/accounts/check'):
        return {'accounts': [{'id': 'synthetic-local',
                              'workspace_backend_origin': 'https://chatgpt.com',  # lint-rules: allow-literal synthetic routing metadata only
                              'account_routing_override': 'NO_CONSTRAINT'}]}
    if path.startswith('/backend-api/wham/config/bundle'):
        return {'requirements_toml': {}}
    if path.startswith('/backend-api/wham/settings/user'):
        return {'commit_attribution_enabled': False}
    return None


class Edit:
    def __init__(self, fixture, observed):
        self.fixture = fixture
        self.ledger = observed['photo_edit'] = {'edits': 0, 'inputs': 0, 'path_fields': 0, 'snapshot_outputs': 0,
                                               'note': False, 'renders': 0}
        self.image = 'data:image/jpeg;base64,' + fixture['jpeg']

    def post(self, path, body):
        if path == '/mcp':
            return self.mcp(body)
        assert path == '/v1/images/edits', 'Generate called instead of Edit'
        assert body.get('images') == [{'image_url': self.image}], 'Edit input differs from history JPEG'
        assert not any('path' in key for key in body), 'Edit request contains a path'
        self.ledger['edits'] += 1
        self.ledger['inputs'] += len(body['images'])
        return 200, {'created': 1, 'data': [{'b64_json': self.fixture['png']}]}

    def mcp(self, body):
        method = body.get('method')
        if method == 'initialize':
            result = {'protocolVersion': body['params']['protocolVersion'], 'capabilities': {'tools': {}},
                      'serverInfo': {'name': 'photo-edit-fixture', 'version': '1'}}
        elif method == 'notifications/initialized':
            return 202, None
        elif method == 'tools/list':
            result = {'tools': [{'name': 'test.snapshot', 'description': 'Return a synthetic JPEG to runner history',
                                 'inputSchema': {'type': 'object', 'properties': {}, 'additionalProperties': False},
                                 'annotations': {'readOnlyHint': True, 'destructiveHint': False}}]}
        else:
            assert method == 'tools/call' and body['params']['name'] == 'test.snapshot', 'wrong scripted MCP tool'
            assert body['params'].get('arguments', {}) == {}, 'unexpected snapshot fixture arguments'
            self.ledger['snapshot_outputs'] += 1
            result = {'content': [{'type': 'image', 'mimeType': 'image/jpeg', 'data': self.fixture['jpeg']}], 'isError': False}
        return 200, {'jsonrpc': '2.0', 'id': body['id'], 'result': result}

    def model(self, request, step):
        assert request['model'] == 'gpt-6.1-sol', 'wrong edit model'
        blocks = [item['tools'] for item in request['input'] if 'tools' in item]
        assert len(blocks) == 1, 'expected direct tool namespace block'
        names = [(namespace['name'], tool['name']) for namespace in blocks[0] for tool in namespace['tools']]
        assert names.count(('image_gen', 'imagegen')) == 1, 'missing direct native imagegen'
        assert ('functions', 'screen_render') in names, 'paired screen tool was not offered'
        if step == 0:
            assert ('functions', 'test_snapshot') in names, 'snapshot fixture tool was not offered'
            return call(SNAPSHOT, 'functions', 'test_snapshot', {})
        if step == 1:
            assert self.ledger['snapshot_outputs'] == 1, 'snapshot tool output was not read'
            outputs = [item['output'] for item in request['input'] if item.get('call_id') == SNAPSHOT
                       and item['type'] == 'function_call_output']
            assert len(outputs) == 1 and [part['image_url'] for part in outputs[0] if part['type'] == 'input_image'] == [self.image], 'wrong history JPEG'
            return call(EDIT, 'image_gen', 'imagegen', {'prompt': 'Watercolor', 'num_last_images_to_include': 1})
        if step == 2:
            note = f"Edited image saved: {self.fixture['path']}, show it with Image url {self.fixture['url']}"
            texts = [part['text'] for item in request['input'] if item.get('role') == 'developer'
                     for part in item['content'] if part.get('type') == 'input_text']
            assert texts.count(note) == 1, 'same-turn committed image note missing before screen_render'
            self.ledger['note'] = True
            return call(SCREEN, 'functions', 'screen_render', {'messages': self.messages()})
        assert step == 3, 'unexpected image runner follow-up'
        outputs = [item for item in request['input'] if item.get('call_id') == SCREEN and item['type'] == 'function_call_output']
        assert len(outputs) == 1, 'missing screen_render result'
        self.ledger['renders'] += 1
        return {'type': 'message', 'id': 'photo-finished', 'role': 'assistant', 'status': 'completed',
                'content': [{'type': 'output_text', 'text': ANSWER, 'annotations': []}]}

    def messages(self):
        return [
            {'version': '1.0', 'createSurface': {'surfaceId': 'edited',
                                                'catalogId': 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json'}},  # lint-rules: allow-literal A2UI catalog identifier, never fetched
            {'version': '1.0', 'updateComponents': {'surfaceId': 'edited', 'components': [
                {'id': 'root', 'component': 'Column', 'children': ['image']},
                {'id': 'image', 'component': 'Image', 'url': self.fixture['url']}]}}
        ]


def call(call_id, namespace, name, arguments):
    return {'type': 'function_call', 'id': call_id, 'call_id': call_id, 'namespace': namespace,
            'name': name, 'arguments': json.dumps(arguments), 'status': 'completed'}
