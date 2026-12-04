"""Read channel pitch-wheel curves when importing a Standard MIDI file."""
from bisect import bisect_right


def _simplify(points, tolerance=.018):
    if len(points) <= 2:
        return points
    pending = [(0, len(points)-1)]
    retained = {0,len(points)-1}
    while pending:
        first,last = pending.pop()
        if last-first<2:
            continue
        lo,a = points[first]
        hi,b = points[last]
        error,index = max((abs(p-(a+(b-a)*(t-lo)/(hi-lo))),i)
                          for i,(t,p) in enumerate(points[first+1:last],first+1))
        if error > tolerance:
            retained.add(index)
            pending.extend(((first,index),(index,last)))
    indices=sorted(retained)
    if len(indices)>400:
        indices=[indices[round(i*(len(indices)-1)/399)] for i in range(400)]
    return [points[i] for i in indices]


def instrument_bends(instrument):
    wheel={event.time: event.pitch for event in instrument.pitch_bends}
    if not wheel:
        return [], []
    # Preserve ordering when pitch range and wheel are set at the same tick.
    setup = sorted((cc.time,i,cc.number,cc.value) for i,cc in enumerate(instrument.control_changes)
                   if cc.number in {101,100,6,38})
    settings=iter(setup)
    next_setting=next(settings,None)
    msb=lsb=127
    semitones,cents=2,0
    ticks,offsets=[],[]
    for time,value in sorted(wheel.items()):
        while next_setting and next_setting[0]<=time:
            _,_,cc,v=next_setting
            if cc==101:
                msb=v
            elif cc==100:
                lsb=v
            elif (msb,lsb)==(0,0):
                if cc==6:
                    semitones=v
                else:
                    cents=v
            next_setting=next(settings,None)
        ticks.append(time)
        offsets.append(max(-48,min(48,value/8192*(semitones+cents/100))))
    return ticks,offsets


def bends_for_note(ticks,offsets,start,end):
    first=bisect_right(ticks,start+1e-8)
    last=bisect_right(ticks,end-1e-8)
    base=offsets[first-1] if first else 0
    points=[(0.,base)]
    points.extend((round(t-start,7),v) for t,v in zip(ticks[first:last],offsets[first:last])
                  if round(t-start,7)>0)
    points=list(dict(points).items())
    if not any(abs(v) > 1e-5 for _,v in points):
        return ()
    return tuple(_simplify(points))
