"""Strict fake-provider witness for in-session loop context and speech."""


def accept_loop(marker, connection, value, observed, frame, emit):
    content = value.get('content', [])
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
        reply = f'Loop check {count} completed.'
        frame(connection, {'type': 'output_transcript.added', 'item': {'text': reply}})
        emit({'event': 'provider.wake_response', 'transcript': reply})
        return True
    return False


def accept_live_wake(script, connection, value, observed, frame, emit):
    if value.get('type') != 'session.context.append':
        return False
    if script.loop_marker:
        return accept_loop(script.loop_marker, connection, value, observed, frame, emit)
    content = value.get('content')
    if value.get('channel') is None and any(part['text'].startswith(script.wake['text']) for part in content):
        assert content == [{'type': 'input_text', 'text': script.wake_input()}], 'wrong live wake input'
        observed['wake_items'] = observed.get('wake_items', 0) + 1
        assert observed['wake_items'] == 1, 'duplicate live wake input'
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
