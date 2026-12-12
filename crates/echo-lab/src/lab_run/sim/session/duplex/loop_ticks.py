"""Strict fake-provider witness for in-session loop context and speech."""
import json


def realtime_offer(content_type, body):
    boundary = content_type.split('boundary=', 1)[1].strip('"').encode()
    parts = {}
    for part in body.split(b'--' + boundary)[1:-1]:
        head, _, data = part[2:-2].partition(b'\r\n\r\n')
        name = head.decode().split('name="', 1)[1].split('"', 1)[0]
        parts[name] = data.decode()
    session = json.loads(parts['session'])
    names = {tool['name'] for tool in session['tools']}
    assert {'background_agent', 'set_timer', 'list_wakes', 'cancel_wake', 'stop_loop'} <= names, \
        'missing realtime wake tools'
    return parts['sdp']


def realtime_delegate(connection, delegation, frame):
    request = delegation['content'][0]['text']
    frame(connection, {'type': 'conversation.item.input_audio_transcription.completed',
                       'item_id': 'alarm-user', 'content_index': 0, 'transcript': request})
    frame(connection, {'type': 'response.created', 'response': {'id': 'alarm-handoff'}})
    frame(connection, {'type': 'conversation.item.done', 'item': {
        'id': 'alarm-item', 'type': 'function_call', 'name': 'background_agent', 'call_id': 'alarm-delegate',
        'arguments': json.dumps({'prompt': request})}})
    frame(connection, {'type': 'response.done', 'response': {'id': 'alarm-handoff'}})


# The bridge's request to speak a delegated answer the voice left unspoken.
HANDED_BACK = 'The agent has finished the request the user just made.'


def delegate_tick(script, connection, observed, frame, emit):
    """As GPT-Live on the Echo (dev.57): the tick's voice delegates instead of replying."""
    value = script.begin(len(observed['delegations']))
    frame(connection, value)
    emit({'event': 'provider.delegation', 'delegation_id': value['item']['id'],
          'request': value['item']['content'][0]['text']})


def handback(script, connection, value, observed, frame, emit):
    """The voice never speaks a handed-back answer by itself; asked once more, it
    speaks it ('speak') or stays silent ('ignore'), as the tick's turn says."""
    turn = script.turn()
    answer = script.turns[turn][-1]
    assert observed['appends'][-1] == f'session-turn-{turn}', 'handback speech before the handback'
    assert value['content'][0]['text'].endswith(answer['say']), 'handback speech without the answer'
    emit({'event': 'provider.handback', 'mode': answer['handback']})
    if answer['handback'] == 'speak':
        reply = f'Loop check {turn} completed.'
        frame(connection, {'type': 'output_transcript.added', 'item': {'text': reply}})
        emit({'event': 'provider.wake_response', 'transcript': reply})


def accept_loop(script, connection, value, observed, frame, emit):
    content, marker = value.get('content', []), script.loop_marker
    if value.get('channel') == 'speakable' and content and content[0].get('text', '').startswith(HANDED_BACK):
        handback(script, connection, value, observed, frame, emit)
        return True
    text = next((item['text'] for item in content if marker in item.get('text', '')), None)
    if text is None:
        return False
    count = observed.get('wake_items', 0)
    if value.get('channel') is None:
        tick = count + 1
        assert text.endswith(f'{marker} (tick {tick})'), 'wrong loop tick context'
        observed['wake_items'] = tick
        return True
    if value.get('channel') == 'speakable':
        requested = observed.get('wake_speech_requests', 0)
        assert count == requested + 1, 'loop speech without one new tick'
        assert text.endswith(f'{marker} (tick {count})'), 'wrong loop tick speech request'
        observed['wake_speech_requests'] = count
        if count < len(script.turns):
            delegate_tick(script, connection, observed, frame, emit)
            return True
        reply = f'Loop check {count} completed.'
        frame(connection, {'type': 'output_transcript.added', 'item': {'text': reply}})
        emit({'event': 'provider.wake_response', 'transcript': reply})
        return True
    return False


def live_tail(observed, open_, emit):
    """A Live reply's audio streams on after its turn.done (wake_live.rs)."""
    observed['tail_open'] = open_
    emit({'event': 'provider.tail', 'open': open_})


def accept_live_wake(script, connection, value, observed, frame, emit):
    if value.get('type') != 'session.context.append':
        return False
    if script.loop_marker:
        return accept_loop(script, connection, value, observed, frame, emit)
    content = value.get('content')
    if value.get('channel') is None and any(part['text'].startswith(script.wake['text']) for part in content):
        assert content == [{'type': 'input_text', 'text': script.wake_input()}], 'wrong live wake input'
        observed['wake_items'] = observed.get('wake_items', 0) + 1
        assert observed['wake_items'] == 1, 'duplicate live wake input'
        return True
    if value.get('channel') == 'speakable' and observed.get('tail_open'):
        # As GPT-Live on the Echo (dev.55): a speech request that comes while
        # the last reply's audio still streams after its turn.done goes unanswered.
        observed['wake_speech_ignored'] = observed.get('wake_speech_ignored', 0) + 1
        emit({'event': 'provider.wake_ignored', 'text': script.wake['text']})
        return True
    if value.get('channel') == 'speakable':
        assert observed.get('wake_items', 0) == 1, 'speech request before live wake input'
        assert content == [{'type': 'input_text', 'text': script.wake['text']}], 'wrong speakable text'
        observed['wake_speech_requests'] = observed.get('wake_speech_requests', 0) + 1
        assert observed['wake_speech_requests'] == 1, 'duplicate wake speech request'
        text = script.wake['text'] + ' received.'
        frame(connection, {'type': 'output_transcript.added', 'item': {'text': text}})
        emit({'event': 'provider.wake_response', 'transcript': text})
        return True
    return False
