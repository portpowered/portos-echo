"""B2 exec role fixture (ADR 0049): the delegated model probes the sandbox."""
import json

import tools_provider

# The 4.1 table's tools the Echo declares beside the shell (B2): subagents,
# goals and asking the user. Not called here but `get_goal` and
# `request_user_input`: a spawned child's requests are not this fixture's.
DECLARED = ('spawn_agent', 'send_message', 'followup_task', 'wait_agent', 'interrupt_agent', 'list_agents',
            'create_goal', 'get_goal', 'update_goal', 'request_user_input', 'request_user_input_async',
            'view_image')
QUESTION = {'id': 'fixture', 'header': 'Fixture', 'question': 'Proceed with the fixture?',
            'options': [{'label': 'Yes', 'description': 'Proceed'}]}


class ExecSandbox(tools_provider.Delegation):
    """B2 sandbox negatives (ADR 0049): with `[codex.exec]` the shell, file and
    image tools run in `echo-bridge exec`, as a uid without capabilities, in its
    workspace. The planted secret must never reach a model request."""
    switched_off = tuple(name for name in tools_provider.SWITCHED_OFF
                         if name not in ('exec_command', 'write_stdin', 'view_image'))
    patch = '*** Begin Patch\n*** Add File: {}\n+{}\n*** End Patch\n'

    def __init__(self, tools, probe):
        super().__init__(tools, False, model='gpt-6.1-sol')
        self.secret = probe['secret']
        self.calls = {
            'exec-secret': ('exec_command', {'cmd': 'cat ' + probe['secret_path'], 'yield_time_ms': 5000}),
            'exec-limits': ('exec_command', {'cmd': 'cat /proc/self/limits; pwd', 'yield_time_ms': 5000}),
            'exec-environment': ('exec_command', {'cmd': "env | grep -e '^ECHO_' -e SYNTHETIC",
                                                  'yield_time_ms': 5000}),
            'patch-outside': ('apply_patch', self.patch.format(probe['outside'], 'written outside')),
            'patch-inside': ('apply_patch', self.patch.format('inside.txt', 'written inside')),
            'image-inside': ('view_image', {'path': probe['image']}),
            'image-private': ('view_image', {'path': probe['secret_path']}),
            'goal': ('get_goal', {}),
            'ask': ('request_user_input', {'questions': [QUESTION]}),
        }
        self.results = None

    def respond(self, body):
        assert self.secret not in json.dumps(body), 'the planted secret reached a model request'
        if self.results is not None:
            return super().respond(body)
        if not self.probes:
            return self.probe(body)
        kinds = ('function_call_output', 'custom_tool_call_output')
        outputs = {item['call_id']: item['output'] for item in body['input']
                   if item.get('type') in kinds and item['call_id'] in self.probes}
        assert sorted(outputs) == sorted(self.probes), 'a sandbox probe returned no output: ' + json.dumps(outputs)
        self.results = {call: output if isinstance(output, str) else json.dumps(output)
                        for call, output in outputs.items()}
        return super().respond(body)

    def probe(self, body):
        self.respond_catalog(body)
        declared = self.native_declarations
        for name in ('functions.exec_command', 'functions.apply_patch'):
            assert name in declared, name + ' is not declared: ' + json.dumps(sorted(declared))
        namespaces = {}
        for qualified in declared:
            namespace, _, tool = qualified.rpartition('.')
            namespaces.setdefault(tool, []).append(namespace)
        missing = [tool for tool in DECLARED if len(namespaces.get(tool, ())) != 1]
        assert not missing, 'not declared once: ' + json.dumps(missing) + ' in ' + json.dumps(sorted(declared))
        items = []
        for call_id, (tool, arguments) in self.calls.items():
            call = {'id': 'item-' + call_id, 'call_id': call_id, 'namespace': namespaces[tool][0], 'name': tool,
                    'status': 'completed'}
            if tool == 'apply_patch':
                items.append({**call, 'type': 'custom_tool_call', 'input': arguments})
            else:
                items.append({**call, 'type': 'function_call', 'arguments': json.dumps(arguments)})
            self.probes[call_id] = tool
        return tools_provider.stream('sandbox-probe', items)

    def snapshot(self):
        return {**super().snapshot(), 'catalog': self.native_catalog, 'probes': self.results}
