"""The bridge's media declarations as lowered on the model wire."""

MEDIA_TOOLS = [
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
    {'name': 'upload_file',
     'description': 'Send a file from the configured media or workspace root to a presigned HTTPS upload URL.',
     'inputSchema': {'type': 'object', 'properties': {
         'path': {'type': 'string'}, 'upload_url': {'type': 'string'},
         'headers': {'type': 'object', 'properties': {}, 'additionalProperties': {'type': 'string'}},
         'field': {'type': 'string'}},
                     'required': ['path', 'upload_url'], 'additionalProperties': False}},
]
