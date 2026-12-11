----------------------------- MODULE Admission -----------------------------
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS BiasedDeadline, StartJobs, EndJobs, TextWindow, MicWindow,
          CaptureWindow, ScreenWindow, EndWindow

None == 0
Kinds == {"mic", "text", "screen"}
Waiting == {"new", "pending"}
Window(kind) == CASE kind = "mic" -> MicWindow
                 [] kind = "text" -> TextWindow
                 [] OTHER -> ScreenWindow

\* Clock phases each contain up to four half-second ticks. The last value
\* of a phase is also the origin of the following phase.
Zero == <<0, 0>>
Elapsed(timer) == 4 * timer[1] + timer[2]
Advance(timer) == IF timer[2] = 4
                  THEN <<timer[1] + 1, 1>>
                  ELSE <<timer[1], timer[2] + 1>>

VARIABLES starts, ends, owner, capture, runs, closed

vars == <<starts, ends, owner, capture, runs, closed>>

Init ==
    /\ starts = [s \in StartJobs |-> [kind |-> "mic", result |-> "new",
                       count |-> 0, timer |-> Zero, competing |-> FALSE,
                       opened |-> 0, withinWindow |-> TRUE]]
    /\ ends = [e \in EndJobs |-> [target |-> None, result |-> "new",
                                  count |-> 0, timer |-> Zero]]
    /\ owner = None
    /\ capture = [s \in StartJobs |-> "unused"]
    /\ runs = [s \in StartJobs |-> "none"]
    /\ closed = [s \in StartJobs |-> 0]

ReceiveStart(s, kind) ==
    /\ starts[s].result = "new"
    /\ ~(\E other \in StartJobs: other # owner /\ starts[other].result = "pending")
    /\ starts' = [starts EXCEPT ![s].kind = kind, ![s].result = "pending",
                    ![s].competing = owner # None]
    /\ UNCHANGED <<ends, owner, capture, runs, closed>>

AnswerStart(s, result) ==
    /\ Elapsed(starts[s].timer) <= Window(starts[s].kind)
    /\ starts' = [starts EXCEPT ![s].result = result, ![s].count = @ + 1, ![s].timer = Zero,
                   ![s].withinWindow = Elapsed(starts[s].timer) <= Window(starts[s].kind),
                   ![s].kind = "mic"]

ReserveMic(s) ==
    /\ owner = None
    /\ starts[s].result = "pending"
    /\ starts[s].kind = "mic"
    /\ ~starts[s].competing
    /\ Elapsed(starts[s].timer) < CaptureWindow
    /\ capture[s] = "unused"
    /\ owner' = s
    /\ capture' = [capture EXCEPT ![s] = "reserved"]
    /\ UNCHANGED <<starts, ends, runs, closed>>

\* The device supplies the reservation ID. Only the router can open a
\* matching capture and enqueue it. No reservation can be reused.
QueueCapture(s) ==
    /\ owner = s
    /\ capture[s] = "reserved"
    /\ Elapsed(starts[s].timer) < CaptureWindow
    /\ capture' = [capture EXCEPT ![s] = "queued"]
    /\ starts' = [starts EXCEPT ![s].opened = @ + 1]
    /\ UNCHANGED <<ends, owner, runs, closed>>

TakeCapture(s) ==
    /\ owner = s
    /\ capture[s] = "queued"
    /\ ~BiasedDeadline \/ Elapsed(starts[s].timer) < CaptureWindow
    /\ capture' = [capture EXCEPT ![s] = "owned"]
    /\ runs' = [runs EXCEPT ![s] = "owned"]
    /\ UNCHANGED <<starts, ends, owner, closed>>

\* Refusal covers missing capture, cancellation or a competing stop.
\* The old deadline arm loses the link run already waiting in the queue.
RefuseMic(s) ==
    /\ owner = s
    /\ \/ capture[s] = "reserved"
       \/ capture[s] = "owned"
       \/ /\ capture[s] = "queued"
          /\ Elapsed(starts[s].timer) >= CaptureWindow
    /\ runs[s] \in {"none", "owned"}
    /\ starts[s].result = "pending"
    /\ AnswerStart(s, "NOT_READY")
    /\ owner' = None
    /\ capture' = [capture EXCEPT ![s] =
          CASE @ = "queued" /\ BiasedDeadline -> "leaked"
            [] @ \in {"queued", "owned"} -> "ended"
            [] OTHER -> "discarded"]
    /\ runs' = [runs EXCEPT ![s] = "none"]
    /\ UNCHANGED <<ends, closed>>

AdmitText(s) ==
    /\ owner = None
    /\ starts[s].result = "pending"
    /\ starts[s].kind # "mic"
    /\ Elapsed(starts[s].timer) < Window(starts[s].kind)
    /\ ~starts[s].competing
    /\ owner' = s
    /\ runs' = [runs EXCEPT ![s] = "owned"]
    /\ UNCHANGED <<starts, ends, capture, closed>>

\* The bridge produces each lifecycle observation independently of the
\* command job returning its outcome.
RunStart(s) ==
    /\ owner = s
    /\ runs[s] = "owned"
    /\ starts[s].result = "OK" \/ starts[s].kind # "mic" \/ Elapsed(starts[s].timer) >= CaptureWindow
    /\ runs' = [runs EXCEPT ![s] = "wire-open"]
    /\ UNCHANGED <<starts, ends, owner, capture, closed>>

BridgeStart(s) ==
    /\ runs[s] = "wire-open"
    /\ runs' = [runs EXCEPT ![s] = "bridge-open"]
    /\ UNCHANGED <<starts, ends, owner, capture, closed>>

SessionStart(s) ==
    /\ runs[s] = "bridge-open"
    /\ runs' = [runs EXCEPT ![s] = "active"]
    /\ UNCHANGED <<starts, ends, owner, capture, closed>>

ReplyStart(s) ==
    /\ owner = s
    /\ starts[s].result = "pending"
    /\ runs[s] \in {"owned", "wire-open", "bridge-open", "active"}
    /\ starts[s].kind # "mic" \/ Elapsed(starts[s].timer) >= CaptureWindow
    /\ Elapsed(starts[s].timer) <= Window(starts[s].kind)
    /\ AnswerStart(s, "OK")
    /\ UNCHANGED <<ends, owner, capture, runs, closed>>

ResolveOtherStart(s) ==
    LET competing == starts[s].competing \/ owner # None
        deliver == /\ owner # None
                   /\ starts[s].kind # "mic"
                   /\ runs[owner] = "active"
                   /\ starts[owner].result = "OK"
                   /\ Elapsed(starts[s].timer) < Window(starts[s].kind)
    IN
    /\ owner # s
    /\ starts[s].result = "pending"
    /\ competing \/ Elapsed(starts[s].timer) >=
                         IF starts[s].kind = "mic" THEN CaptureWindow ELSE Window(starts[s].kind)
    /\ \/ /\ deliver
          /\ AnswerStart(s, "DELIVERED")
       \/ AnswerStart(s, IF competing THEN "BUSY" ELSE "NOT_READY")
    /\ UNCHANGED <<ends, owner, capture, runs, closed>>

ReceiveEnd(e, s) ==
    /\ ends[e].result = "new"
    /\ starts[s].result = "OK"
    /\ ends' = [ends EXCEPT ![e].target = s, ![e].result = "pending"]
    /\ UNCHANGED <<starts, owner, capture, runs, closed>>

RequestClose(e) ==
    LET s == ends[e].target IN
    /\ ends[e].result = "pending"
    /\ owner = s
    /\ starts[s].result = "OK"
    /\ runs[s] = "active"
    /\ runs' = [runs EXCEPT ![s] = "closing"]
    /\ UNCHANGED <<starts, ends, owner, capture, closed>>

\* Natural completion provides liveness even when callers omit end-session.
NaturalClose(s) ==
    /\ starts[s].result = "OK"
    /\ runs[s] = "active"
    /\ ~(\E e \in EndJobs: ends[e].result = "pending" /\ ends[e].target = s)
    /\ runs' = [runs EXCEPT ![s] = "closing"]
    /\ UNCHANGED <<starts, ends, owner, capture, closed>>

DeviceEnd(s) ==
    /\ runs[s] = "closing"
    /\ runs' = [runs EXCEPT ![s] = "device-ended"]
    /\ capture' = [capture EXCEPT ![s] = IF @ = "owned" THEN "ended" ELSE @]
    /\ UNCHANGED <<starts, ends, owner, closed>>

WyomingEnd(s) ==
    /\ runs[s] = "device-ended"
    /\ runs' = [runs EXCEPT ![s] = "wire-ended"]
    /\ UNCHANGED <<starts, ends, owner, capture, closed>>

BridgeEnd(s) ==
    /\ runs[s] = "wire-ended"
    /\ runs' = [runs EXCEPT ![s] = "ended"]
    /\ closed' = [closed EXCEPT ![s] = @ + 1]
    /\ owner' = None
    /\ UNCHANGED <<starts, ends, capture>>

ReplyEnd(e) ==
    LET s == ends[e].target
        ended == runs[s] \in {"device-ended", "wire-ended", "ended"}
        gone == owner # s
        due == Elapsed(ends[e].timer) = EndWindow
    IN
    /\ ends[e].result = "pending"
    /\ ended \/ gone \/ due
    /\ ends' = [ends EXCEPT ![e] = [target |-> None, timer |-> Zero,
                  result |-> IF ended THEN "OK" ELSE IF gone THEN "NOT_FOUND" ELSE "NOT_READY",
                  count |-> @.count + 1]]
    /\ UNCHANGED <<starts, owner, capture, runs, closed>>

Tick ==
    /\ starts' = [s \in StartJobs |->
          IF starts[s].result = "pending" /\ Elapsed(starts[s].timer) < Window(starts[s].kind)
          THEN [starts[s] EXCEPT !.timer = Advance(@)] ELSE starts[s]]
    /\ ends' = [e \in EndJobs |->
          IF ends[e].result = "pending" /\ Elapsed(ends[e].timer) < EndWindow
          THEN [ends[e] EXCEPT !.timer = Advance(@)] ELSE ends[e]]
    /\ <<starts', ends'>> # <<starts, ends>>
    /\ UNCHANGED <<owner, capture, runs, closed>>

StartWork(s) ==
    \/ ReserveMic(s) \/ QueueCapture(s) \/ TakeCapture(s) \/ RefuseMic(s)
    \/ AdmitText(s) \/ RunStart(s) \/ BridgeStart(s) \/ SessionStart(s)
    \/ ReplyStart(s) \/ ResolveOtherStart(s) \/ NaturalClose(s)
    \/ DeviceEnd(s) \/ WyomingEnd(s) \/ BridgeEnd(s)

EndWork(e) == RequestClose(e) \/ ReplyEnd(e)

Next ==
    \/ \E s \in StartJobs, kind \in Kinds: ReceiveStart(s, kind)
    \/ \E s \in StartJobs: StartWork(s)
    \/ \E e \in EndJobs, s \in StartJobs: ReceiveEnd(e, s)
    \/ \E e \in EndJobs: EndWork(e)
    \/ Tick

Spec ==
    /\ Init
    /\ [][Next]_vars
    /\ WF_vars(Tick)
    /\ \A s \in StartJobs: WF_vars(StartWork(s))
    /\ \A e \in EndJobs: WF_vars(EndWork(e))

AtMostOneActiveSession ==
    Cardinality({s \in StartJobs: runs[s] \notin {"none", "ended"}}) <= 1

EveryStartGetsOneReply ==
    \A s \in StartJobs: starts[s].count = IF starts[s].result \in Waiting THEN 0 ELSE 1

NoLeakedRun ==
    \A s \in StartJobs:
        /\ capture[s] # "leaked"
        /\ capture[s] \in {"queued", "owned"} => owner = s

OneRunPerCaptureWindow ==
    \A s \in StartJobs:
        /\ starts[s].opened <= 1
        /\ starts[s].opened = IF capture[s] \in {"queued", "owned", "ended", "leaked"} THEN 1 ELSE 0
        /\ capture[s] = "owned" => runs[s] # "none"

BusyOrDeliveredInWindow ==
    \A s \in StartJobs:
        /\ starts[s].competing /\ starts[s].result \notin Waiting =>
              starts[s].result \in {"BUSY", "DELIVERED"}
        /\ starts[s].result \in {"BUSY", "DELIVERED"} => starts[s].withinWindow

Admitted(s) == starts[s].result = "OK"
EndedOnce(s) == closed[s] = 1
AdmittedEventuallyEndedOnce == \A s \in StartJobs: Admitted(s) ~> EndedOnce(s)
StartEventuallyAnswered == \A s \in StartJobs: (starts[s].result = "pending") ~> (starts[s].count = 1)
CaptureEventuallyClosed ==
    \A s \in StartJobs: (capture[s] \in {"queued", "owned"}) ~> (capture[s] = "ended")

============================================================================
