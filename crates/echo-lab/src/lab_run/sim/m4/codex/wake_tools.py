"""Timer and schedule declarations as lowered on the runner's model wire."""

STRING = {'type': 'string'}
PARAMS = {'type': 'object', 'properties': {}}
LOOP_CONDITION = {'oneOf': [
    {'type': 'object', 'additionalProperties': False, 'required': ['source', 'path', 'change'],
     'properties': {'source': {'type': 'string', 'enum': ['file']}, 'path': STRING,
                    'change': {'type': 'string', 'enum': ['created', 'modified', 'removed']}}},
    {'type': 'object', 'additionalProperties': False, 'required': ['source', 'task_id'],
     'properties': {'source': {'type': 'string', 'enum': ['cloud_task']}, 'task_id': STRING}},
]}


def tool(name, description, properties, required=None):
    shape = {'type': 'object', 'properties': properties, 'additionalProperties': False}
    if required is not None:
        shape['required'] = required
    return {'name': name, 'description': description, 'inputSchema': shape}


WAKE_TOOLS = [
    tool('set_timer', 'Set a timer that wakes the Echo at a given time or after a duration.', {
        'label': STRING, 'in_seconds': {'type': 'integer'}, 'at': STRING, 'prompt': STRING,
        'params': PARAMS, 'speak': {'type': 'boolean'},
    }, ['label']),
    tool('set_schedule', 'Schedule a recurring wake using five cron fields and an optional IANA time zone.', {
        'label': STRING, 'cron': STRING, 'tz': STRING, 'prompt': STRING, 'params': PARAMS,
        'until': STRING, 'max_fires': {'type': 'integer'},
    }, ['label', 'cron', 'prompt']),
    tool('update_wake', 'Replace an armed wake\'s prompt, parameters or label.', {
        'id': STRING, 'prompt': STRING, 'params': PARAMS, 'label': STRING,
    }, ['id']),
    tool('list_wakes', 'List armed wakes and their next times.', {}, []),
    tool('cancel_wake', 'Cancel an armed wake by ID.', {'id': STRING}, ['id']),
    tool('start_loop', 'Repeat a wake in the current voice session until its cap.', {
        'label': STRING, 'every_seconds': {'type': 'integer'}, 'prompt': STRING,
        'params': PARAMS, 'max_minutes': {'type': 'integer'}, 'max_fires': {'type': 'integer'},
        'until': LOOP_CONDITION,
    }, ['label', 'every_seconds', 'prompt']),
    tool('stop_loop', 'Stop one loop by ID or all loops in the current voice session.', {'id': STRING}, []),
]
