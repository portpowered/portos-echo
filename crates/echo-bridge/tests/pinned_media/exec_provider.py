"""B2 exec role fixture (ADR 0049): the delegated model probes the sandbox."""
import json

import tools_provider


class ExecSandbox(tools_provider.Delegation):
    """B2 sandbox negatives (ADR 0049): with `[codex.exec]` the shell and file
    tools run in `echo-bridge exec`, as a uid without capabilities, in its
    workspace. The planted secret must never reach a model request."""
    switched_off = tuple(name for name in tools_provider.SWITCHED_OFF if name not in ('exec_command', 'write_stdin'))
    patch = '*** Begin Patch\n*** Add File: {}\n+{}\n*** End Patch\n'

    def __init__(self, tools, probe):
        super().__init__(tools, False, model='gpt-6.1-sol')
        self.secret = probe['secret']
        self.calls = {
            'exec-secret': ('exec_command', {'cmd': 'cat ' + probe['secret_path'], 'yield_time_ms': 5000}),
            'exec-limits': ('exec_command', {'cmd': 'cat /proc/self/limits; pwd', 'yield_time_ms': 5000}),
            'patch-outside': ('apply_patch', self.patch.format(probe['outside'], 'written outside')),
            'patch-inside': ('apply_patch', self.patch.format('inside.txt', 'written inside')),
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
        items = []
        for call_id, (tool, arguments) in self.calls.items():
            call = {'id': 'item-' + call_id, 'call_id': call_id, 'namespace': 'functions', 'name': tool,
                    'status': 'completed'}
            if tool == 'apply_patch':
                items.append({**call, 'type': 'custom_tool_call', 'input': arguments})
            else:
                items.append({**call, 'type': 'function_call', 'arguments': json.dumps(arguments)})
            self.probes[call_id] = tool
        return tools_provider.stream('sandbox-probe', items)

    def snapshot(self):
        return {**super().snapshot(), 'catalog': self.native_catalog, 'probes': self.results}
