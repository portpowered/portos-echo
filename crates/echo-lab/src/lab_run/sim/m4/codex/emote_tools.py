"""show_emotion and the emote library tools (ADR 0054), as the bridge declares them."""

STEPS = ('Instead of name: faces shown one after another, such as counting on her fingers or a short routine. Pick '
         'the emote for each step and how long it shows, 500 to 8000 ms; up to 20000 ms in all; a longer sequence '
         'still plays, each step shortened to fit. A later call stops the rest.')
EMOTE_NAME = {'type': 'string', 'description': "The emote's name, as list_emotes gives it."}
EMOTE_TOOLS = [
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
         'steps': {'type': 'array', 'minItems': 2, 'maxItems': 12, 'description': STEPS, 'items': {
             'type': 'object', 'properties': {'name': {'type': 'string', 'description': "An emote's name, as for name."},
                                              'duration_ms': {'type': 'integer', 'minimum': 500, 'maximum': 8000}},
             'required': ['name', 'duration_ms'], 'additionalProperties': False}}},
                     'additionalProperties': False}},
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
]


def lower_show_emotion(properties):
    """The pinned Codex drops numeric bounds and maxItems, but keeps minItems."""
    properties['duration_ms'].pop('minimum')
    properties['duration_ms'].pop('maximum')
    properties['steps'].pop('maxItems')
    properties['steps']['items']['properties']['duration_ms'] = {'type': 'integer'}
