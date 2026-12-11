"""Local Responses/delegation observer; emits no arbitrary model input or secrets."""
import json
import struct
from copy import deepcopy
from audio_tools import AUDIO_TOOLS
# The production bridge appends its two session builtins after MCP discovery,
# then show_emotion and the emote library: every sim world serves the screen.
EMOTE_NAME = {'type': 'string', 'description': "The emote's name, as list_emotes gives it."}
SESSION_TOOLS = [
    {'name': 'extend_session', 'description': 'Extend listening for this voice session within its configured bound.',
     'inputSchema': {'type': 'object', 'properties': {'seconds': {'type': 'integer', 'minimum': 1}},
                     'required': ['seconds'], 'additionalProperties': False}},
    {'name': 'end_session', 'description': 'End this voice session now, stopping any reply and work still in progress.',
     'inputSchema': {'type': 'object', 'properties': {}, 'additionalProperties': False}},
    {'name': 'show_emotion',
     'description': "Make a face on the Echo's screen for a moment, then the face returns. "
                    'Use it sparingly, when the tone calls for it, and never instead of an answer.',
     'inputSchema': {'type': 'object', 'properties': {
         'name': {'type': 'string', 'description': "An emote's name. Built in: happy, sad, angry, surprised, laughing, "
                  'love, confused, sleepy, wink, thinking, wave, nod, shake_head, thumbs_up, one, two, three, four, '
                  'five, six, seven, eight, nine, ten, rock, paper, scissors, middle_finger. list_emotes also lists '
                  'those saved on this Echo.'},
         'duration_ms': {'type': 'integer', 'minimum': 500, 'maximum': 8000,
                         'description': 'Milliseconds the face shows, 500 to 8000; default 4000.'},
         'steps': {'type': 'array', 'minItems': 2, 'maxItems': 12,
                   'description': 'Instead of name: faces shown one after another, such as counting on her fingers '
                                  'or a short routine. Pick the emote for each step and how long it shows, 500 to '
                                  '8000 ms; at most 20000 ms in all. A later call stops the rest.',
                   'items': {'type': 'object', 'properties': {
                       'name': {'type': 'string', 'description': "An emote's name, as for name."},
                       'duration_ms': {'type': 'integer', 'minimum': 500, 'maximum': 8000}},
                             'required': ['name', 'duration_ms'], 'additionalProperties': False}}},
                     'additionalProperties': False}},
    # The emote library tools follow show_emotion (ADR 0054).
    {'name': 'list_emotes',
     'description': 'List the emotes show_emotion can play, with what each looks like, and the rules '
                    'a saved emote follows. `drawable` says whether the screen plays library emotes '
                    "now; `clips` are the active pack's own faces.",
     'inputSchema': {'type': 'object', 'properties': {}, 'additionalProperties': False}},
    {'name': 'get_emote',
     'description': "Read an emote's definition, to change it. Version 0 is a built-in's own.",
     'inputSchema': {'type': 'object', 'properties': {
         'name': EMOTE_NAME, 'version': {'type': 'integer', 'description': 'Default: the current version.'}},
                     'required': ['name'], 'additionalProperties': False}},
    {'name': 'save_emote',
     'description': 'Save an emote, a short movement of the screen character that show_emotion plays,'
                    " as its name's next version; a built-in name overrides the built-in. Bones "
                    'rotate [x, y, z] degrees from a T-pose with the arms straight out: head x > 0 '
                    'nods down, y > 0 turns to her left, z > 0 tilts to her right shoulder; spine x >'
                    ' 0 leans forward; leftUpperArm z -70 and rightUpperArm z 70 put the arms at her '
                    'sides; leftLowerArm y < 0 and rightLowerArm y > 0 bend the elbows. A keyframe '
                    'with only t_ms returns to her own pose. list_emotes gives the rules; a refusal '
                    'names the field and the reason.',
     'inputSchema': {'type': 'object', 'properties': {'emote': {
         'type': 'object', 'description': 'The definition: format, name, description, duration_ms, loop and keyframes.',
         'properties': {}}}, 'required': ['emote'], 'additionalProperties': False}},
    {'name': 'remove_emote',
     'description': 'Remove a saved emote and all its versions. Removing a saved built-in name brings'
                    ' the built-in back.',
     'inputSchema': {'type': 'object', 'properties': {'name': EMOTE_NAME},
                     'required': ['name'], 'additionalProperties': False}},
] + AUDIO_TOOLS
SESSION_NAMES = [tool['name'] for tool in SESSION_TOOLS]
# Codex's own default tools, declared ahead of the bridge's catalog on a
# conventional model (B2). Every other declaration is still compared exactly.
CODEX_OWN = ('request_user_input', 'multi_agent_v1', 'get_goal', 'create_goal', 'update_goal')


def bridge_tools(tools):
    return [tool for tool in tools if tool.get('name') not in CODEX_OWN]


def function_tools(tools):
    expected = [{'type': 'function', 'name': tool['name'], 'description': tool['description'],
                 # Codex closes each dynamic object schema on the wire.
                 'parameters': {**deepcopy(tool['inputSchema']), 'additionalProperties': False},
                 'strict': False} for tool in tools + SESSION_TOOLS]
    # The same pin drops numeric bounds while lowering JSON schema to its
    # tool-schema type. Assert that measured representation exactly.
    session = {tool['name']: tool['parameters']['properties'] for tool in expected[-len(SESSION_TOOLS):]}
    session['extend_session']['seconds'].pop('minimum')
    session['show_emotion']['duration_ms'].pop('minimum')
    session['show_emotion']['duration_ms'].pop('maximum')
    steps = session['show_emotion']['steps']
    steps.pop('minItems')
    steps.pop('maxItems')
    steps['items']['properties']['duration_ms'].pop('minimum')
    steps['items']['properties']['duration_ms'].pop('maximum')
    return expected + [{'type': 'web_search', 'external_web_access': True}]


# A world with a home also offers the six connection tools (MCP connections
# Task 7) after the session tools. Lowering drops their string length bounds.
CONNECTION_NAME = {'type': 'string', 'description': "The service's name, as the user said it, e.g. notion."}
CONNECTION_EMPTY = {'type': 'object', 'properties': {}, 'additionalProperties': False}
CONNECTION_TOOLS = [
    {'name': 'list_connections',
     'description': 'List the services the Echo can connect to and those already connected, each with its source '
                    '(catalog, user or chatgpt) and state (available, connecting, connected, off, needs_sign_in or '
                    'error).',
     'inputSchema': CONNECTION_EMPTY},
    {'name': 'connect_service',
     'description': "Connect a service so its tools reach you. Shows a QR code on the Echo's screen for the user to "
                    'scan with a phone: a ChatGPT connector is linked there in ChatGPT, any other service signs in on '
                    "the same Wi-Fi. Give url only for a service's MCP server address that the user names.",
     'inputSchema': {'type': 'object', 'properties': {'name': CONNECTION_NAME, 'url': {'type': 'string'}},
                     'required': ['name'], 'additionalProperties': False}},
    {'name': 'connect_status',
     'description': 'Say whether a sign-in is waiting for the phone, and how long it has left.',
     'inputSchema': CONNECTION_EMPTY},
    {'name': 'cancel_connect',
     'description': 'Cancel the sign-in that is waiting and clear its QR code.',
     'inputSchema': CONNECTION_EMPTY},
    {'name': 'disconnect_service',
     'description': 'Disconnect a service: remove it and forget its sign-in. A ChatGPT connector is turned off on '
                    'the Echo and stays linked in ChatGPT.',
     'inputSchema': {'type': 'object', 'properties': {'name': CONNECTION_NAME}, 'required': ['name'],
                     'additionalProperties': False}},
    {'name': 'set_connection_approval',
     'description': 'Set whether a connected service may change things: approve lets its tools run, read_only '
                    'refuses its write tools.',
     'inputSchema': {'type': 'object', 'properties': {
         'name': CONNECTION_NAME, 'mode': {'type': 'string', 'enum': ['approve', 'read_only']}},
                     'required': ['name', 'mode'], 'additionalProperties': False}},
]


def homed_tools(tools):
    """`function_tools` for a world with a home: the connection tools follow
    the session tools, ahead of web search."""
    expected = function_tools(tools)
    connections = [{'type': 'function', 'name': tool['name'], 'description': tool['description'],
                    'parameters': deepcopy(tool['inputSchema']), 'strict': False} for tool in CONNECTION_TOOLS]
    return expected[:-1] + connections + expected[-1:]


def response_stream(identity, item):
    response = {'id': identity, 'status': 'completed', 'output': [item]}
    events = [{'type': 'response.created', 'response': {'id': identity, 'status': 'in_progress', 'output': []}},
              {'type': 'response.output_item.done', 'output_index': 0, 'item': item},
              {'type': 'response.completed', 'response': response}]
    return ''.join('event: ' + event['type'] + '\ndata: ' + json.dumps(event) + '\n\n' for event in events).encode()


def exact(connection, count):
    result = b''
    while len(result) < count:
        chunk = connection.recv(count - len(result))
        if not chunk:
            raise EOFError()
        result += chunk
    return result


def read_frame(connection):
    first, second = exact(connection, 2)
    length = second & 127
    if length == 126:
        length = struct.unpack('!H', exact(connection, 2))[0]
    elif length == 127:
        length = struct.unpack('!Q', exact(connection, 8))[0]
    assert length <= 1048576, 'oversized sideband frame'
    mask = exact(connection, 4) if second & 128 else b''
    data = exact(connection, length)
    if mask:
        data = bytes(value ^ mask[index % 4] for index, value in enumerate(data))
    return first & 15, data


class Delegation:
    def __init__(self, tools, negative, exhausted=False, emotion=False):
        self.emotion = emotion
        self.tools = tools
        self.negative = negative
        self.exhausted = exhausted
        self.reply = "I couldn't call test echo." if negative else 'test echo: delegated echo'
        if emotion and not negative:
            self.reply = 'Here is a happy face.'
        self.models = []
        self.delegations = []
        self.appends = []
        self.failure = None

    def begin(self):
        assert not self.delegations, 'duplicate delegation'
        self.delegations.append('delegation-local')
        return {'type': 'delegation.created', 'item': {
            'type': 'delegation', 'target': 'client', 'id': 'delegation-local',
            'content': [{'type': 'input_text', 'text': 'Call ui_show_emotion with name happy and report the result.' if self.emotion else 'Call test_echo with text delegated echo and report the result.'}]}}

    def expected_tools(self):
        expected = function_tools(self.tools)
        expected[1]['parameters']['properties']['ms'].pop('minimum')
        return expected

    def check_tools(self, tools):
        assert bridge_tools(tools) == self.expected_tools(), 'model exposed tools beyond exact dynamic catalog'

    def tool_call(self):
        return ('ui_show_emotion', '{"name":"happy"}') if self.emotion else ('test_echo', '{"text":"delegated echo"}')

    def respond(self, body):
        self.check_tools(body['tools'])
        assert body['model'] == 'gpt-5.4', 'wrong delegated model'
        return self.respond_turn(body)

    def respond_turn(self, body):
        outputs = [item for item in body['input'] if item.get('type') == 'function_call_output']
        index = len(self.models)
        assert index < 2, 'unexpected model retry'
        if index == 0:
            assert not outputs, 'premature tool output'
            item = self.call_item()
        else:
            assert len(outputs) == 1 and outputs[0]['call_id'] == 'tool-local', 'tool identity mismatch'
            # The pinned engine encodes dynamic-tool content as a JSON text value.
            self.check_output(outputs[0]['output'])
            item = {'type': 'message', 'id': 'msg-local', 'role': 'assistant', 'status': 'completed',
                    'content': [{'type': 'output_text', 'text': self.reply, 'annotations': []}]}
        self.models.append({'tools': [tool['name'] for tool in self.expected_tools()[:-1]], 'outputs': len(outputs)})
        return response_stream(f'response-{index}', item)

    def call_item(self):
        name, arguments = self.tool_call()
        return {'type': 'function_call', 'id': 'fc-local', 'call_id': 'tool-local',
                'name': name, 'arguments': arguments, 'status': 'completed'}

    def check_output(self, output):
        if self.negative:
            assert output == 'tool execution failed', 'exact failure output mismatch'
        elif self.emotion:
            content = json.loads(output)
            assert len(content) == 1 and content[0]['type'] == 'text', 'emotion content mismatch'
            assert json.loads(content[0]['text']) == {
                'state': 'emotion', 'name': 'happy', 'frame_ms': 80,
                'frames': ['(^_^)', '(^o^)']}, 'exact animation result mismatch'
        else:
            assert json.loads(output) == [{'type': 'text', 'text': 'delegated echo'}], 'exact tool output mismatch'

    def append(self, value):
        if self.exhausted:
            raise AssertionError('interrupted turn appended a false result')
        assert len(self.models) == 2, 'append before verified output'
        assert value['delegation_item_id'] == 'delegation-local', 'wrong delegation correlation'
        assert value['content'] == [{'type': 'input_text', 'text': self.reply}], 'wrong appended result'
        self.appends.append(value['delegation_item_id'])
        assert len(self.appends) == 1, 'duplicate append'

    def snapshot(self):
        return {'delegations': self.delegations, 'models': self.models, 'appends': self.appends}


class ParityDelegation(Delegation):
    def __init__(self, tools, configured, declarations):
        super().__init__(tools, False)
        self.configured = configured
        self.declarations = declarations

    def expected_tools(self):
        expected = function_tools(self.tools)
        if self.configured:
            expected[1]['parameters']['properties']['ms'].pop('minimum')
        return expected

    def check_tools(self, tools):
        functions = [tool for namespace in tools if namespace['name'] == 'functions'
                     for tool in namespace['tools']]
        expected = self.expected_tools()[:-1]
        names = {spec['name'] for spec in expected}
        assert [tool for tool in functions if tool['name'] in names] == expected, 'direct M4 declarations differ'

    def respond(self, body):
        assert body['model'] == 'gpt-6.2-sol', 'wrong default delegate model'
        blocks = [item['tools'] for item in body['input'] if 'tools' in item]
        if not self.models:
            assert 'tools' not in body and len(blocks) == 1, 'missing native declaration block'
            self.check_tools(blocks[0])
            with open(self.declarations, 'x', encoding='utf-8') as observed:
                json.dump(blocks[0], observed)
        if self.configured:
            return self.respond_turn(body)
        assert not self.models, 'unexpected default model retry'
        assert not any(item.get('type') == 'function_call_output' for item in body['input'])
        self.models.append({'tools': SESSION_NAMES, 'outputs': 0})
        item = {'type': 'message', 'id': 'msg-local', 'role': 'assistant', 'status': 'completed',
                'content': [{'type': 'output_text', 'text': self.reply, 'annotations': []}]}
        return response_stream('response-default', item)

    def call_item(self):
        return {**super().call_item(), 'namespace': 'functions'}

    def append(self, value):
        if self.configured:
            return super().append(value)
        assert len(self.models) == 1 and not self.appends
        assert value['delegation_item_id'] == 'delegation-local'
        assert value['content'] == [{'type': 'input_text', 'text': self.reply}]
        self.appends.append(value['delegation_item_id'])

class MuseDelegation(Delegation):
    utterance = 'Computer, ask Muse to run the test job'
    request = 'Run the test job'

    def __init__(self, tools, reply):
        super().__init__(tools, False)
        self.reply = reply
        self.tool_output = None

    def begin(self):
        event = super().begin()
        event['item']['content'] = [{'type': 'input_text', 'text': self.utterance}]
        return event

    def expected_tools(self):
        tools = function_tools(self.tools)
        return tools[1:-1] + tools[:1] + tools[-1:]

    def check_tools(self, tools):
        assert bridge_tools(tools) == self.expected_tools(), f'Muse fixture catalog mismatch: {tools!r}'

    def tool_call(self):
        return ('ask_muse', json.dumps({'request': self.request}))

    def check_output(self, output):
        assert output == self.reply, 'exact Muse tool output mismatch'
        self.tool_output = output

    def snapshot(self):
        return {**super().snapshot(), 'tool_output': self.tool_output}


class McpDelegation:
    """M5's two native turns, with exact retained model history and outputs."""
    exhausted = False
    reply = 'm5-linked'

    def __init__(self, tools):
        self.tools = tools
        self.models = []
        self.delegations = []
        self.appends = []
        self.failure = None

    def begin(self):
        index = len(self.delegations)
        assert index < 2 and len(self.appends) == index, 'M5 overlapping delegation'
        name = ['m5-linked', 'm5-replayed'][index]
        self.delegations.append(name)
        return {'type': 'delegation.created', 'item': {
            'type': 'delegation', 'target': 'client', 'id': name,
            'content': [{'type': 'input_text', 'text': 'Call test_echo with text m5-linked and report the result.'}]}}

    def respond(self, body):
        expected = function_tools(self.tools)
        tools = bridge_tools(body['tools'])
        assert tools == expected and len(self.tools) == 1, 'M5 exact dynamic catalog mismatch'
        assert body['model'] == 'gpt-5.4', 'M5 wrong delegated model'
        outputs = [item for item in body['input'] if item.get('type') == 'function_call_output']
        index = len(self.models)
        assert index < 4 and len(self.delegations) == index // 2 + 1, 'M5 model order/retry mismatch'
        expected_outputs = [[{'type': 'text', 'text': 'm5-linked'}],
                            'tool authorization required']
        assert len(outputs) == (index + 1) // 2, 'M5 output count mismatch'
        for position, output in enumerate(outputs):
            assert output['call_id'] == f'm5-call-{position}', 'M5 tool identity mismatch'
            actual = json.loads(output['output']) if position == 0 else output['output']
            assert actual == expected_outputs[position], 'M5 exact native output mismatch'
        if index % 2 == 0:
            item = {'type': 'function_call', 'id': f'm5-fc-{index}', 'call_id': f'm5-call-{index // 2}',
                    'name': 'test_echo', 'arguments': '{"text":"m5-linked"}', 'status': 'completed'}
        else:
            item = {'type': 'message', 'id': f'm5-msg-{index}', 'role': 'assistant', 'status': 'completed',
                    'content': [{'type': 'output_text', 'text': self.reply, 'annotations': []}]}
        self.models.append({'tools': [tool['name'] for tool in tools[:-1]], 'outputs': len(outputs)})
        response = {'id': f'm5-response-{index}', 'status': 'completed', 'output': [item]}
        events = [{'type': 'response.created', 'response': {'id': response['id'], 'status': 'in_progress', 'output': []}},
                  {'type': 'response.output_item.done', 'output_index': 0, 'item': item},
                  {'type': 'response.completed', 'response': response}]
        return ''.join('event: ' + event['type'] + '\ndata: ' + json.dumps(event) + '\n\n' for event in events).encode()

    def append(self, value):
        index = len(self.appends)
        assert len(self.models) == (index + 1) * 2, 'M5 append before verified output'
        assert value['delegation_item_id'] == self.delegations[index], 'M5 append identity mismatch'
        assert value['content'] == [{'type': 'input_text', 'text': self.reply}], 'M5 append content mismatch'
        self.appends.append(value['delegation_item_id'])

    def snapshot(self):
        return {'delegations': self.delegations, 'models': self.models, 'appends': self.appends}


class PortosDelegation(McpDelegation):
    """Script only the model boundary and derive the action from real discovery output."""
    utterance = 'Computer, turn off twin room lights'

    def __init__(self, tools, readonly):
        super().__init__(tools)
        self.readonly = readonly
        self.outputs = []
        self.reply = None

    def begin(self):
        assert not self.delegations, 'duplicate Port OS delegation'
        self.delegations.append('m5-home')
        return {'type': 'delegation.created', 'item': {
            'type': 'delegation', 'target': 'client', 'id': 'm5-home',
            'content': [{'type': 'input_text', 'text': self.utterance}]}}

    def respond(self, body):
        expected = function_tools(self.tools)
        tools = bridge_tools(body['tools'])
        assert tools == expected, f"Port OS dynamic catalog mismatch: {body['tools']!r}"
        assert body['model'] == 'gpt-5.4', 'Port OS wrong delegated model'
        instructions = body.get('instructions')
        if instructions is None:
            # Codex at rust-v0.171.0 sends the base instructions as the first developer message.
            first = body['input'][0]
            assert (first.get('type'), first.get('role')) == ('message', 'developer'), 'runner input shape'
            instructions = first['content'][0]['text']
        assert 'Lights need no extra confirmation.' in instructions, 'missing default runner guidance'
        assert 'Describe a queued or pending action as submitted and stop.' in instructions, 'missing pending guidance'
        assert "read the resolved lights' fresh power state once" in instructions, 'missing power confirmation guidance'
        outputs = [item for item in body['input'] if item.get('type') == 'function_call_output']
        index = len(self.models)
        assert self.reply is None, 'Port OS model request after final reply'
        assert index <= 3, 'Port OS model retry'
        assert len(outputs) == index and outputs[:max(0, index - 1)] == self.outputs, 'Port OS tool history mismatch'
        self.outputs = outputs
        for i, output in enumerate(outputs):
            assert output['call_id'] == f'home-call-{i}', 'Port OS tool call mismatch'
        item = self.item(index, outputs)
        self.models.append({'tools': [tool['name'] for tool in tools[:-1]], 'outputs': index})
        key = f'home-response-{index}'
        events = [{'type': 'response.created', 'response': {'id': key, 'status': 'in_progress', 'output': []}},
                  {'type': 'response.output_item.done', 'output_index': 0, 'item': item},
                  {'type': 'response.completed', 'response': {'id': key, 'status': 'completed', 'output': [item]}}]
        return ''.join('event: ' + event['type'] + '\ndata: ' + json.dumps(event) + '\n\n' for event in events).encode()

    def item(self, index, outputs):
        endpoint_query = {'query': {'name': {'eq': 'Twin one'}}}
        if index == 0:
            name, args = ('endpoint_query', endpoint_query) if self.readonly else (
                'group_query', {'query': {'name': {'eq': 'Twin room'}, 'role': {'eq': 'ROOM'}}})
        elif index == 1:
            discovered = self.content(outputs[0])['results']
            if not self.readonly and len(discovered) != 1:
                text = 'Which Twin room did you mean?' if discovered else 'I could not find Twin room.'
                return self.final_reply(index, text)
            target, = discovered
            if self.readonly:
                message = target['interfaces'][0]['messages'][0]['id']
            else:
                assert target['name'] == 'Twin room' and target['role'] == 'ROOM'
                assert self.members(target) == ['light-a', 'light-b']
                message = target['messages'][0]
            name, args = 'control', {'id': target['id'], 'message': message, 'payload': {},
                                     'idempotencyKey': 'twin-room-off-1', 'waitForResult': not self.readonly}
        elif self.readonly and index == 2:
            assert json.loads(outputs[1]['output']) == [{'type': 'text', 'text':
                'mcp.scope_insufficient: control requires message:send. Link Echo to Port OS again to control devices.'}]
            name, args = 'endpoint_query', {**endpoint_query, 'expand': ['power'], 'forceDeviceAttributeQuery': True}
        elif not self.readonly and index == 2:
            if outputs[1]['output'] == 'tool execution failed':
                return self.final_reply(index, 'I could not confirm the Twin room lights were turned off.')
            receipt = self.content(outputs[1])
            if receipt['status'] in ('QUEUED', 'IN_PROGRESS'):
                assert receipt['results'] == [] and receipt['errors'] == [], 'unexpected pending outcome'
                return self.final_reply(index, 'I sent the request to turn off the Twin room lights.')
            members = self.members(self.content(outputs[0])['results'][0])
            assert receipt['status'] == 'SUCCEEDED' and receipt['errors'] == [], 'unexpected dispatch outcome'
            assert sorted(item['targetId'] for item in receipt['results']) == members, 'wrong dispatch targets'
            name, args = 'endpoint_query', {'query': {'id': {'in': members}},
                                           'expand': ['power'], 'forceDeviceAttributeQuery': True}
        else:
            readings = self.content(outputs[2])['results']
            if self.readonly:
                assert self.power(readings) == {'light-a': 'ON'}, 'read-only state changed'
                reply = 'Link Echo to Port OS again to control devices.'
            else:
                members = self.members(self.content(outputs[0])['results'][0])
                assert self.power(readings) == dict.fromkeys(members, 'OFF'), 'lights are not confirmed off'
                reply = 'The Twin room lights are off.'
            return self.final_reply(index, reply)
        return {'type': 'function_call', 'id': f'home-fc-{index}', 'call_id': f'home-call-{index}',
                'name': name, 'arguments': json.dumps(args), 'status': 'completed'}

    def final_reply(self, index, text):
        self.reply = text
        return {'type': 'message', 'id': f'home-msg-{index}', 'role': 'assistant', 'status': 'completed',
                'content': [{'type': 'output_text', 'text': text, 'annotations': []}]}

    @staticmethod
    def members(room):
        return sorted(member['endpointId'] for member in room['members'])

    @staticmethod
    def power(readings):
        return {device['id']: attribute['value']['value']
                for device in readings for interface in device['interfaces']
                if interface['name'] == 'port1/systems/zero/capability-interfaces/power'
                for attribute in interface['attributes']
                if attribute['name'] == 'power' and attribute['freshness'] == 'FRESH'}

    @staticmethod
    def content(output):
        content = json.loads(output['output'])
        assert len(content) == 1 and content[0]['type'] == 'text', 'Port OS tool output shape'
        return json.loads(content[0]['text'])

    def append(self, value):
        assert self.reply is not None and not self.appends, 'Port OS append before verified tool outputs or duplicate'
        assert value['delegation_item_id'] == 'm5-home', 'Port OS append identity mismatch'
        assert value['content'] == [{'type': 'input_text', 'text': self.reply}], 'Port OS append content mismatch'
        self.appends.append('m5-home')
