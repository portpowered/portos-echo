------------------------------- MODULE Reply -------------------------------
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS CutSettledWhileListening, MaxTurns, MaxQueue, MaxTick

Earcon == 0
NoFrame == 0
ReplyIds == 1..(MaxTurns + 1)
PlayIds == ReplyIds \cup {Earcon}
Terminal == {"Played", "Cut", "Failed"}
ClearBarge == [elapsed |-> 0, quiet |-> 0, armed |-> FALSE]
EmptyAudio == [queued |-> <<>>, staged |-> NoFrame]
FirstReply == [id |-> 0, input |-> "Idle", sent |-> FALSE]

VARIABLES phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio,
          earcon, speaker, plays, wire, lastPlayed, idle, handBack, micFinished

vars == <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio,
          earcon, speaker, plays, wire, lastPlayed, idle, handBack, micFinished>>

Init ==
    /\ phase = "Listening"
    /\ reply = FirstReply
    /\ receipt = "Waiting"
    /\ cutReceipts = 0
    /\ floor = [turn |-> 1, spent |-> FALSE, speaking |-> FALSE]
    /\ cuts = [turn \in 1..MaxTurns |-> 0]
    /\ barge = ClearBarge
    /\ receive = NoFrame
    /\ audio = EmptyAudio
    /\ earcon \in {"Requested", "Idle"}
    /\ speaker = {}
    /\ plays = [id \in PlayIds |-> [started |-> FALSE, outcomes |-> <<>>]]
    /\ wire = <<>>
    /\ lastPlayed = [id |-> Earcon, expected |-> "None", applied |-> "None"]
    /\ idle = 0
    /\ handBack = 0
    /\ micFinished = FALSE

BetweenReplies == phase \in {"Listening", "Retired"}
Accepting == phase = "Replying" /\ reply.input \in {"Open", "Tail"}
Run == phase # "Closed"
Closed == phase = "Closed"
Settled == receipt \in {"Played", "Retired"}

\* Realtime, including one in-flight frame across the receive-generation fence.
ReplyStart ==
    /\ BetweenReplies
    /\ reply.id < MaxTurns + 1
    /\ phase' = "Replying"
    /\ reply' = [id |-> reply.id + 1, input |-> "Open", sent |-> FALSE]
    /\ receipt' = "Waiting"
    /\ idle' = 0
    /\ handBack' = 0
    /\ UNCHANGED <<cutReceipts, floor, cuts, barge, receive, audio, earcon, speaker, plays, wire,
                   lastPlayed, micFinished>>

\* Track one frame in flight. Further arrivals can still reset quiet while
\* that frame is pending, even when the pacer is full and forwarding is held.
CallAudio(audible) ==
    /\ Accepting /\ reply.input = "Open"
    /\ receive' = IF receive = NoFrame THEN reply.id ELSE receive
    /\ barge' = IF audible /\ barge.armed THEN [barge EXCEPT !.quiet = 0] ELSE barge
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, audio, earcon, speaker, plays, wire,
                   lastPlayed, idle, handBack, micFinished>>

ReplyEnd ==
    /\ phase = "Replying" /\ reply.input = "Open"
    /\ handBack = 0
    /\ reply' = [reply EXCEPT !.input = "Tail"]
    /\ UNCHANGED <<phase, receipt, cutReceipts, floor, cuts, barge, receive, audio, earcon, speaker,
                   plays, wire, lastPlayed, idle, handBack, micFinished>>

SpeechSign ==
    /\ phase \in {"Listening", "Replying", "Retired"} /\ floor.turn \in 1..MaxTurns
    /\ floor' = [floor EXCEPT !.speaking = TRUE]
    /\ barge' = IF phase = "Replying" /\ ~floor.spent
                THEN [elapsed |-> 0, quiet |-> barge.quiet, armed |-> TRUE]
                ELSE barge
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, cuts, receive, audio, earcon, speaker, plays,
                   wire, lastPlayed, idle, handBack, micFinished>>

Rearm == [turn |-> floor.turn + 1, spent |-> FALSE, speaking |-> FALSE]

SpeechEnd ==
    /\ phase \in {"Listening", "Replying", "Retired"} /\ floor.speaking
    /\ floor' = IF floor.spent /\ ~barge.armed THEN Rearm ELSE [floor EXCEPT !.speaking = FALSE]
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, cuts, barge, receive, audio, earcon, speaker,
                   plays, wire, lastPlayed, idle, handBack, micFinished>>

\* Barge holds forwarding while the call's audible frames can reset quiet.
BargeTick ==
    /\ barge.armed /\ barge.elapsed < MaxTick
    /\ barge' = [barge EXCEPT !.elapsed = @ + 1, !.quiet = IF @ < 2 THEN @ + 1 ELSE @]
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, receive, audio, earcon, speaker,
                   plays, wire, lastPlayed, idle, handBack, micFinished>>

CutDue == reply.input # "Open" \/ barge.quiet = 2

BargeExpires ==
    /\ barge.armed /\ barge.elapsed = MaxTick /\ ~CutDue
    /\ barge' = ClearBarge
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, receive, audio, earcon, speaker,
                   plays, wire, lastPlayed, idle, handBack, micFinished>>

Cut ==
    /\ phase = "Replying" /\ barge.armed /\ CutDue
    /\ phase' = "Cutting"
    /\ cuts' = [cuts EXCEPT ![floor.turn] = @ + 1]
    /\ floor' = IF floor.speaking THEN [floor EXCEPT !.spent = TRUE] ELSE Rearm
    /\ reply' = [reply EXCEPT !.input = "Stopped"]
    /\ audio' = EmptyAudio
    /\ barge' = ClearBarge
    /\ handBack' = 0
    /\ UNCHANGED <<receipt, cutReceipts, receive, earcon, speaker, plays, wire, lastPlayed, idle, micFinished>>

\* The bridge joins any started reply Play before settling a cut and reports
\* whether it started. The mutant injects a settlement claiming Play started
\* while Listening. The device FIFO tracks acknowledgments independently.
CutSettled ==
    /\ (phase = "Cutting" /\ reply.id \notin speaker)
       \/ (CutSettledWhileListening /\ phase = "Listening")
    /\ phase' = "Retired"
    /\ LET receiptOwed == IF phase = "Listening" THEN TRUE ELSE plays[reply.id].started
       IN cutReceipts' = IF receiptOwed /\ ~Settled THEN cutReceipts + 1 ELSE cutReceipts
    /\ receipt' = "Retired"
    /\ idle' = 0
    /\ UNCHANGED <<reply, floor, cuts, barge, receive, audio, earcon, speaker, plays, wire,
                   lastPlayed, handBack, micFinished>>

\* The pacer may receive an old generation after a cut and even after restart.
CurrentFrame == Accepting /\ receive = reply.id

QueueFrame ==
    /\ receive # NoFrame
    /\ audio' = IF CurrentFrame
                THEN [audio EXCEPT !.queued = Append(IF Len(@) = MaxQueue THEN Tail(@) ELSE @, receive)]
                ELSE audio
    /\ receive' = NoFrame
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, earcon, speaker,
                   plays, wire, lastPlayed, idle, handBack, micFinished>>

StageFrame ==
    /\ Accepting /\ Len(audio.queued) > 0 /\ audio.staged = NoFrame /\ ~barge.armed
    /\ audio' = [queued |-> Tail(audio.queued), staged |-> Head(audio.queued)]
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, earcon,
                   speaker, plays, wire, lastPlayed, idle, handBack, micFinished>>

SendFrame ==
    /\ Accepting /\ audio.staged = reply.id /\ ~barge.armed /\ reply.id \in speaker
    /\ audio' = [audio EXCEPT !.staged = NoFrame]
    /\ reply' = [reply EXCEPT !.sent = TRUE]
    /\ UNCHANGED <<phase, receipt, cutReceipts, floor, cuts, barge, receive, earcon, speaker,
                   plays, wire, lastPlayed, idle, handBack, micFinished>>

StopOutput ==
    /\ phase = "Replying" /\ reply.input = "Tail"
    /\ plays[reply.id].started
    /\ audio = EmptyAudio /\ ~CurrentFrame /\ ~barge.armed
    /\ reply' = [reply EXCEPT !.input = "Stopped"]
    /\ UNCHANGED <<phase, receipt, cutReceipts, floor, cuts, barge, receive, audio, earcon,
                   speaker, plays, wire, lastPlayed, idle, handBack, micFinished>>

\* The speaker adapter and the voice event consumer see separate milestones.
Acquire(id) ==
    /\ speaker = {}
    /\ ~plays[id].started
    /\ speaker' = speaker \cup {id}
    /\ plays' = [plays EXCEPT ![id].started = TRUE]

Release(id, outcome) ==
    /\ speaker' = speaker \ {id}
    /\ plays' = [plays EXCEPT ![id].outcomes = Append(@, outcome)]

EarconStart ==
    /\ Run /\ earcon = "Requested"
    /\ Acquire(Earcon)
    /\ earcon' = "Active"
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio,
                   wire, lastPlayed, idle, handBack, micFinished>>

PlayStart ==
    /\ phase = "Replying" /\ earcon = "Idle"
    /\ Acquire(reply.id)
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio,
                   earcon, wire, lastPlayed, idle, handBack, micFinished>>

DevicePlayed(id) ==
    /\ id \in speaker
    /\ id = Earcon \/ reply.input = "Stopped"
    /\ Release(id, IF phase = "Cutting" /\ id # Earcon THEN "Cut" ELSE "Played")
    /\ wire' = Append(wire, id)
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio,
                   earcon, lastPlayed, idle, handBack, micFinished>>

\* An error joins the Play and enters close cleanup without inventing Played.
PlayFailed(id) ==
    /\ id \in speaker
    /\ Release(id, "Failed")
    /\ earcon' = "Idle"
    /\ phase' = "Closing"
    /\ reply' = [reply EXCEPT !.input = "Stopped"]
    /\ audio' = EmptyAudio
    /\ barge' = ClearBarge
    /\ handBack' = 0
    /\ UNCHANGED <<receipt, cutReceipts, floor, cuts, receive, wire, lastPlayed, idle, micFinished>>

Expected(id) ==
    IF id = Earcon THEN "Earcon"
    ELSE IF phase = "Replying" /\ id = reply.id THEN "Reply"
    ELSE "Cut"

DeliverPlayed ==
    /\ Len(wire) > 0
    /\ phase # "Cutting" \/ Head(wire) = Earcon
    /\ LET id == Head(wire)
           applied == IF earcon = "Active" THEN "Earcon"
                      ELSE IF cutReceipts > 0 THEN "Cut" ELSE "Reply"
       IN /\ wire' = Tail(wire)
          /\ lastPlayed' = [id |-> id, expected |-> Expected(id), applied |-> applied]
          /\ earcon' = IF applied = "Earcon" THEN "Idle" ELSE earcon
          /\ cutReceipts' = IF applied = "Cut" THEN cutReceipts - 1 ELSE cutReceipts
          /\ receipt' = IF applied = "Reply" THEN IF reply.sent THEN "Played" ELSE "Retired"
                        ELSE receipt
    /\ UNCHANGED <<phase, reply, floor, cuts, barge, receive, audio, speaker, plays,
                   idle, handBack, micFinished>>

Listen ==
    /\ phase = "Replying" /\ Settled /\ ~barge.armed
    /\ phase' = "Listening"
    /\ idle' = 0
    /\ UNCHANGED <<reply, receipt, cutReceipts, floor, cuts, barge, receive, audio, earcon, speaker,
                   plays, wire, lastPlayed, handBack, micFinished>>

HandBack ==
    /\ BetweenReplies /\ idle = 0 /\ handBack = 0
    /\ handBack' = MaxTick
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio, earcon,
                   speaker, plays, wire, lastPlayed, idle, micFinished>>

WaitTick ==
    /\ BetweenReplies /\ idle < MaxTick
    /\ idle' = idle + 1
    /\ handBack' = IF handBack > 0 THEN handBack - 1 ELSE 0
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio, earcon,
                   speaker, plays, wire, lastPlayed, micFinished>>

BeginClose(explicit) ==
    /\ BetweenReplies /\ speaker = {} /\ Len(wire) = 0
    /\ explicit \/ (idle = MaxTick /\ handBack = 0)
    /\ phase' = "Closing"
    /\ earcon' = "Idle"
    /\ handBack' = 0
    /\ UNCHANGED <<reply, receipt, cutReceipts, floor, cuts, barge, receive, audio,
                   speaker, plays, wire, lastPlayed, idle, micFinished>>

CaptureEnded ==
    /\ Run /\ ~micFinished
    /\ micFinished' = TRUE
    /\ UNCHANGED <<phase, reply, receipt, cutReceipts, floor, cuts, barge, receive, audio, earcon,
                   speaker, plays, wire, lastPlayed, idle, handBack>>

FinishClose ==
    /\ phase = "Closing" /\ micFinished /\ Len(wire) = 0
    /\ phase' = "Closed"
    /\ UNCHANGED <<reply, receipt, cutReceipts, floor, cuts, barge, receive, audio, earcon,
                   speaker, plays, wire, lastPlayed, idle, handBack, micFinished>>

DeviceActions == \E id \in PlayIds : DevicePlayed(id) \/ PlayFailed(id)
ResolveBarge == Cut \/ BargeExpires

Next ==
    \/ ReplyStart \/ (\E audible \in BOOLEAN : CallAudio(audible)) \/ ReplyEnd \/ SpeechSign \/ SpeechEnd
    \/ BargeTick \/ ResolveBarge \/ CutSettled
    \/ QueueFrame \/ StageFrame \/ SendFrame \/ StopOutput
    \/ EarconStart \/ PlayStart \/ DeviceActions \/ DeliverPlayed \/ Listen
    \/ HandBack \/ WaitTick \/ BeginClose(TRUE) \/ BeginClose(FALSE) \/ CaptureEnded \/ FinishClose
    \/ (Closed /\ UNCHANGED vars)

\* Once the finite reply admissions stop, an unfinished input ends, the
\* held or draining output progresses, and timers and close cleanup run.
\* Earcon or device failure is allowed; fairness demands progress, not success.
Spec ==
    /\ Init /\ [][Next]_vars
    /\ WF_vars(ReplyEnd) /\ WF_vars(BargeTick) /\ SF_vars(ResolveBarge)
    /\ WF_vars(QueueFrame) /\ WF_vars(StageFrame) /\ WF_vars(SendFrame) /\ WF_vars(StopOutput)
    /\ WF_vars(EarconStart) /\ WF_vars(PlayStart) /\ WF_vars(DeviceActions) /\ WF_vars(DeliverPlayed)
    /\ WF_vars(CutSettled) /\ WF_vars(Listen) /\ WF_vars(WaitTick) /\ WF_vars(BeginClose(FALSE))
    /\ WF_vars(CaptureEnded) /\ WF_vars(FinishClose)

OneCutPerUserTurn == \A turn \in 1..MaxTurns : cuts[turn] <= 1
DelayedReceiptNeverCompletesReplacement == lastPlayed.expected = lastPlayed.applied
NoAudioQueuedWhileRefusing == ~Accepting => audio = EmptyAudio
PacerFramesMatchReply ==
    /\ \A slot \in 1..Len(audio.queued) : audio.queued[slot] = reply.id
    /\ audio.staged # NoFrame => audio.staged = reply.id
FullQueueCanStillObserveAudio ==
    (Accepting /\ reply.input = "Open" /\ barge.armed /\ Len(audio.queued) = MaxQueue)
    => ENABLED (CallAudio(TRUE) /\ barge'.quiet = 0)
OneSpeakerOwner == Cardinality(speaker) <= 1
EveryPlayOneOutcome ==
    \A id \in PlayIds :
        LET play == plays[id] IN
            IF play.started /\ id \notin speaker
            THEN Len(play.outcomes) = 1 /\ play.outcomes[1] \in Terminal
            ELSE play.outcomes = <<>>
ClosedImpliesMicFinished == Closed => micFinished
RunEventuallyCloses == Run ~> Closed

=============================================================================
