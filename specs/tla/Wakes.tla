------------------------------- MODULE Wakes -------------------------------
EXTENDS Naturals, FiniteSets

CONSTANTS ParkedCamera, WatchOpensSecondCall
ASSUME /\ ParkedCamera \in BOOLEAN
       /\ WatchOpensSecondCall \in BOOLEAN

VARIABLES state, callOpen, wakes, parkedFor, clock, cameraOn, lastDelivery
vars == <<state, callOpen, wakes, parkedFor, clock, cameraOn, lastDelivery>>

MaxTick == 4
TimerDeadline == 2
LoopCap == 2
WakeIds == {"timer", "loop", "watch"}
CallSlots == {"primary", "duplicate"}

Wake(id, armed, presence) ==
    [kind |-> id, durable |-> (id = "timer"), armed |-> armed,
     cancelled |-> FALSE, fired |-> 0, presence |-> presence]

Init ==
    /\ state = "Idle"
    /\ callOpen = {}
    /\ wakes = [id \in WakeIds |-> Wake(id, id = "timer", FALSE)]
    /\ parkedFor = 0
    /\ clock = 0
    /\ cameraOn = FALSE
    /\ lastDelivery = [origin |-> "none", via |-> "none", odd |-> FALSE]

\* Toggle one bit so consecutive deliveries from the same origin stay visible.
RecordDelivery(origin, via) ==
    lastDelivery' = [origin |-> origin, via |-> via, odd |-> ~lastDelivery.odd]

OpenCall(origin) ==
    /\ state # "Active"
    /\ state' = "Active"
    /\ callOpen' = {"primary"}
    /\ parkedFor' = 0
    /\ cameraOn' = FALSE
    /\ RecordDelivery(origin, "start")

InjectWhileActive(origin) ==
    /\ state = "Active"
    /\ RecordDelivery(origin, "inject")
    /\ UNCHANGED <<state, callOpen, parkedFor, cameraOn>>

DeliverWake(origin) == OpenCall(origin) \/ InjectWhileActive(origin)

WakeWord == OpenCall("wake_word") /\ UNCHANGED <<wakes, clock>>

\* StartSession represents an admitted start with text. An admitted wake
\* without a live call reuses the logical session slot when it is parked.
StartSession == DeliverWake("remote") /\ UNCHANGED <<wakes, clock>>

Arm(id, presence) ==
    /\ state = "Active"
    /\ ~wakes[id].armed
    /\ wakes' = [wakes EXCEPT ![id] = Wake(id, TRUE, presence)]
    /\ UNCHANGED <<state, callOpen, parkedFor, clock, cameraOn, lastDelivery>>

TimerDue ==
    /\ wakes["timer"].armed
    /\ clock >= TimerDeadline
    /\ wakes' = [wakes EXCEPT !["timer"].armed = FALSE, !["timer"].fired = @ + 1]
    /\ DeliverWake("timer")
    /\ UNCHANGED clock

LoopTick ==
    /\ wakes["loop"].armed
    /\ wakes' = [wakes EXCEPT !["loop"].armed = (wakes["loop"].fired + 1 < LoopCap),
                             !["loop"].fired = @ + 1]
    /\ InjectWhileActive("loop")
    /\ UNCHANGED clock

WatchFires ==
    /\ wakes["watch"].armed
    /\ (state = "Active" \/ ~wakes["watch"].presence \/ cameraOn)
    /\ wakes' = [wakes EXCEPT !["watch"].armed = FALSE, !["watch"].fired = @ + 1]
    /\ IF WatchOpensSecondCall /\ state = "Active"
       THEN /\ callOpen' = callOpen \cup {"duplicate"}
            /\ RecordDelivery("watch", "start")
            /\ UNCHANGED <<state, parkedFor, cameraOn>>
       ELSE DeliverWake("watch")
    /\ UNCHANGED clock

ScopedArmed == {id \in WakeIds : wakes[id].armed /\ ~wakes[id].durable}

CloseTo(destination) ==
    /\ state' = destination
    /\ callOpen' = {}
    /\ parkedFor' = 0

GoIdle ==
    /\ state = "Active"
    /\ ScopedArmed = {}
    /\ CloseTo("Idle")
    /\ cameraOn' = FALSE
    /\ UNCHANGED <<wakes, clock, lastDelivery>>

Park ==
    /\ state = "Active"
    /\ ScopedArmed = {"watch"}
    /\ CloseTo("Parked")
    /\ cameraOn' = (ParkedCamera /\ wakes["watch"].presence)
    /\ UNCHANGED <<wakes, clock, lastDelivery>>

\* A cancelled arming has no further deliveries. Prior ticks of a loop are
\* discarded with that arming. A later Arm starts a fresh scoped entry.
Cancelled(wake) == [wake EXCEPT !.armed = FALSE, !.cancelled = TRUE, !.fired = 0]

Cancel(id) ==
    /\ wakes[id].armed
    /\ wakes' = [wakes EXCEPT ![id] = Cancelled(@)]
    /\ IF state = "Parked" /\ ScopedArmed = {id}
       THEN CloseTo("Idle") /\ cameraOn' = FALSE
       ELSE UNCHANGED <<state, callOpen, parkedFor, cameraOn>>
    /\ UNCHANGED <<clock, lastDelivery>>

EndSession ==
    /\ state # "Idle"
    /\ CloseTo("Idle")
    /\ cameraOn' = FALSE
    /\ wakes' = [id \in WakeIds |-> IF id \in ScopedArmed THEN Cancelled(wakes[id]) ELSE wakes[id]]
    /\ UNCHANGED <<clock, lastDelivery>>

ParkCap == state = "Parked" /\ parkedFor = MaxTick /\ EndSession

\* The park cap has its own elapsed counter even after the timer clock saturates.
Tick ==
    /\ clock < MaxTick \/ (state = "Parked" /\ parkedFor < MaxTick)
    /\ clock' = IF clock < MaxTick THEN clock + 1 ELSE clock
    /\ parkedFor' = IF state = "Parked" /\ parkedFor < MaxTick THEN parkedFor + 1 ELSE parkedFor
    /\ UNCHANGED <<state, callOpen, wakes, cameraOn, lastDelivery>>

Next ==
    \/ WakeWord \/ StartSession \/ TimerDue \/ LoopTick \/ WatchFires
    \/ GoIdle \/ Park \/ EndSession \/ ParkCap \/ Tick
    \/ Arm("loop", FALSE)
    \/ \E presence \in BOOLEAN : Arm("watch", presence)
    \/ \E id \in WakeIds : Cancel(id)

Spec == Init /\ [][Next]_vars /\ WF_vars(Tick) /\ WF_vars(ParkCap) /\ WF_vars(TimerDue)

TypeOK ==
    /\ state \in {"Idle", "Active", "Parked"}
    /\ callOpen \subseteq CallSlots
    /\ wakes \in [WakeIds -> [kind : WakeIds, durable : BOOLEAN, armed : BOOLEAN,
                               cancelled : BOOLEAN, fired : 0..LoopCap, presence : BOOLEAN]]
    /\ \A id \in WakeIds : wakes[id].kind = id /\ wakes[id].durable = (id = "timer")
    /\ parkedFor \in 0..MaxTick
    /\ clock \in 0..MaxTick
    /\ cameraOn \in BOOLEAN
    /\ lastDelivery \in [origin : WakeIds \cup {"none", "wake_word", "remote"},
                         via : {"none", "start", "inject"}, odd : BOOLEAN]

AtMostOneCall == Cardinality(callOpen) <= 1
ActiveIffCallOpen == (state = "Active") <=> (callOpen # {})
ParkedHoldsOnlyWatches ==
    /\ state = "Parked" => ScopedArmed = {"watch"}
    /\ state = "Idle" => ScopedArmed = {}
CancelledNeverFires ==
    \A id \in WakeIds : wakes[id].cancelled => (~wakes[id].armed /\ wakes[id].fired = 0)
DueTimerFiresOnce ==
    /\ wakes["timer"].fired <= 1
    /\ wakes["timer"].fired = 1 => (~wakes["timer"].armed /\ clock >= TimerDeadline)
CameraWhileParkedOnlyIfAllowed ==
    cameraOn => (state = "Parked" /\ ParkedCamera /\ wakes["watch"].armed /\ wakes["watch"].presence)

InjectNeverOpensASecondCall ==
    [][(lastDelivery' # lastDelivery /\ state = "Active") =>
        (lastDelivery'.via = "inject" /\ state' = "Active" /\ callOpen' = callOpen)]_vars
ParkedEventuallyLeaves == (state = "Parked") ~> (state \in {"Active", "Idle"})
DurableTimerEventuallyResolves ==
    wakes["timer"].armed ~> (wakes["timer"].fired = 1 \/ wakes["timer"].cancelled)

=============================================================================
