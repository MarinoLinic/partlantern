"""Convert independent note curves to continuous pitch in audio and MIDI."""
from bisect import bisect_right
from math import ceil

BEND_RANGE = 48


def offset_at(points, seconds):
    if not points:
        return 0.0
    right = bisect_right(points, (seconds, float("inf")))
    if right == 0:
        return points[0][1]
    if right >= len(points):
        return points[-1][1]
    left, start = points[right-1]
    end, finish = points[right]
    return start + (finish-start)*(seconds-left)/(end-left)


def _wheel(channel, offset):
    value = max(0, min(16383, round(8192 + 8192 * offset / BEND_RANGE)))
    return bytes((0xE0 | channel, value & 127, value >> 7))


def events(notes, channel, expressive=False, sustain=()):
    result = [(0., bytes((0xB0 | channel, cc, value)), 0)
              for cc, value in ((101,0),(100,0),(6,BEND_RANGE),(38,0),(101,127),(100,127))] if expressive else []
    result.extend((event.time, bytes((0xB0 | channel, 64, event.value)), 0) for event in sustain)
    for note in notes:
        result.append((note.start, bytes((0x90 | channel, note.pitch, note.velocity)), 3))
        result.append((note.end, bytes((0x80 | channel, note.pitch, 0)), 1))
        if expressive:
            points = note.bends
            samples = {0.0, *(time for time, _ in points if time < note.end-note.start)}
            for (start, old), (end, new) in zip(points, points[1:]):
                if old != new:
                    steps = max(1, ceil((end-start)*90))
                    samples.update(start+(end-start)*i/steps for i in range(1,steps))
            last = None
            for time in sorted(samples):
                data = _wheel(channel, offset_at(points, time))
                if data != last:
                    result.append((note.start+time,data,2))
                    last = data
    return [(time, data) for time,data,_ in sorted(result,key=lambda item:(item[0],item[2]))]


def lanes(project):
    channels = project.channels()
    spare = iter(ch for ch in range(16) if ch != 9 and ch not in channels)
    for i, base in enumerate(channels):
        notes = [n for n in project.notes if n.track == i]
        plain = [n for n in notes if not n.bends]
        bends = sorted((n for n in notes if n.bends),key=lambda n:n.start)
        if not bends or plain:
            yield i, base, False, plain
        groups = []
        for note in bends:
            existing = next((g for g in groups if g[-1].end <= note.start), None)
            if existing is not None:
                existing.append(note)
            else:
                groups.append([note])
        for j, group in enumerate(groups):
            channel = base if j == 0 and not plain else next(spare, None)
            if channel is None:
                raise ValueError("This project needs more than 15 independent pitched MIDI channels.")
            yield i, channel, True, group
