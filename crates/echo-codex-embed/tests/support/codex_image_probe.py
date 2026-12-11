"""Fixtures for the embedded pathless edit journey."""

import base64
import json
import pathlib

CASES = ('thread_tools_include_image_gen', 'edit_uses_last_snapshot_image_without_paths')
JPEG = pathlib.Path(__file__).resolve().parents[4] / 'tests/goldens/lab-frame.jpg'
JPEG_URL = 'data:image/jpeg;base64,' + base64.b64encode(JPEG.read_bytes()).decode()
PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=='


def configure(home, overrides, base):
    home.mkdir(mode=0o700)
    claims = {'exp': 4_000_000_000, 'email': 'local@example.invalid',
              'https://api.openai.com/auth': {'chatgpt_account_id': 'synthetic-local', 'chatgpt_plan_type': 'plus'}}  # lint-rules: allow-literal inert synthetic JWT claim key
    token = 'e30.' + base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip('=') + '.synthetic'
    auth = {'auth_mode': 'chatgpt', 'tokens': {'id_token': token, 'access_token': token,
                                            'refresh_token': 'synthetic-local', 'account_id': 'synthetic-local'},
            'last_refresh': '2096-01-01T00:00:00Z'}
    (home / 'auth.json').write_text(json.dumps(auth))
    (home / 'auth.json').chmod(0o600)
    overrides['chatgpt_base_url'] = base + '/backend-api/'
    overrides['features.api_key_model_discovery'] = False
    del overrides['model_providers.local']['experimental_bearer_token']


def get(path):
    if path.startswith('/backend-api/wham/accounts/check'):
        return {'accounts': [{'id': 'synthetic-local', 'workspace_backend_origin': 'https://chatgpt.com',  # lint-rules: allow-literal synthetic routing metadata only
                              'account_routing_override': 'NO_CONSTRAINT'}]}
    if path.startswith('/backend-api/wham/config/bundle'):
        return {'requirements_toml': {}}
    return None


def model_item(case, body, count):
    blocks = [item['tools'] for item in body['input'] if item.get('type') == 'additional_tools']
    assert len(blocks) == 1, 'stock runner must expose one direct tool block'
    names = [(ns['name'], tool['name']) for ns in blocks[0] for tool in ns['tools']]
    assert names.count(('image_gen', 'imagegen')) == 1, names
    assert not any(name in ('exec', 'shell', 'shell_command', 'view_image') for _, name in names), names
    if case == CASES[1] and count in (1, 2):
        if count == 1:
            namespace, name, arguments = 'functions', 'fixture_snapshot', {}
        else:
            outputs = [item['output'] for item in body['input'] if item.get('call_id') == 'snapshot-local'
                       and item.get('type') == 'function_call_output']
            assert len(outputs) == 1 and len(outputs[0]) == 1, 'snapshot output shape'
            assert outputs[0][0]['type'] == 'input_image' and outputs[0][0]['image_url'] == JPEG_URL
            namespace, name, arguments = 'image_gen', 'imagegen', {'prompt': 'Watercolor', 'num_last_images_to_include': 1}
        call = 'snapshot-local' if count == 1 else 'edit-local'
        return {'id': call, 'call_id': call, 'type': 'function_call', 'namespace': namespace,
                'name': name, 'arguments': json.dumps(arguments), 'status': 'completed'}
    return {'type': 'message', 'id': 'msg-image-local', 'role': 'assistant', 'status': 'completed',
            'content': [{'type': 'output_text', 'text': 'Fixture finished.', 'annotations': []}]}


def verify(case, observed, report):
    assert not observed['external'], observed['external']
    assert observed.get('generates', 0) == 0
    edits = observed.get('edits', [])
    if case == CASES[0]:
        assert len(observed['responses']) == 1 and not edits and report['image'] is None
        print('J11 catalog: chatgpt=1 image_gen.imagegen=1 shell=0 view_image=0 environments=0', flush=True)
    else:
        assert len(observed['responses']) == 3 and len(edits) == 1
        request = edits[0]
        assert set(request) == {'images', 'prompt', 'background', 'model', 'quality', 'size'}, sorted(request)
        assert request['images'] == [{'image_url': JPEG_URL}]
        image = report['image']
        assert pathlib.Path(image['path']).parts[0] == 'generated_images'
        assert bytes(image['bytes']) == base64.b64decode(PNG)
        print(f"J11 edit: edits=1 images=1 exact_jpeg_bytes={JPEG.stat().st_size} paths=0 generates=0 completed_png_bytes={len(image['bytes'])}", flush=True)
