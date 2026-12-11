"""The two audio declarations as lowered on the model wire."""

AUDIO_TOOLS = [
    {'name': 'play_audio',
     'description': 'Play a WAV or MP3 from a local path or HTTPS URL.',
     'inputSchema': {'type': 'object', 'properties': {
         'path': {'type': 'string'}, 'url': {'type': 'string'},
         'volume': {'type': 'number'}, 'loop': {'type': 'boolean'}},
         'oneOf': [{'type': 'object', 'properties': {}, 'required': ['path']},
                   {'type': 'object', 'properties': {}, 'required': ['url']}],
         'additionalProperties': False}},
    {'name': 'stop_audio',
     'description': 'Stop one clip by ID, or all clips when no ID is supplied.',
     'inputSchema': {'type': 'object', 'properties': {'clip_id': {'type': 'string'}},
                     'additionalProperties': False}},
]
