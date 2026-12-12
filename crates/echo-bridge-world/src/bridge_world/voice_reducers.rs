use echo_core_api::{Broken, CommandKind, Commands, Event, EventKind, Now, Subsystem};
use echo_sub_call::LiveCall;
use echo_sub_delegation::Delegation;
use echo_sub_pacer::Pacer;
use echo_sub_session::Session;
use echo_sub_tools::Tools;
use std::time::Duration;

pub(super) struct VoiceReducers;

pub(super) struct State {
    pub(super) playback: echo_sub_pacer::State,
    pub(super) session: echo_sub_session::State,
    pub(super) call: echo_sub_call::State,
    pub(super) delegation: echo_sub_delegation::State,
    pub(super) tools: echo_sub_tools::State,
}

// The generic World has one voice slot. Keep each reducer's state and timer
// independent while stepping session, pacer, call, delegation and tools in
// that order.
impl Subsystem for VoiceReducers {
    type State = State;
    const INPUTS: &'static [EventKind] = &[
        EventKind::Session,
        EventKind::Pacer,
        EventKind::Call,
        EventKind::Delegation,
        EventKind::Tools,
    ];
    const OUTPUTS: &'static [CommandKind] = &[
        CommandKind::StartCapture,
        CommandKind::StopCapture,
        CommandKind::EndSession,
        CommandKind::CutReply,
        CommandKind::OpenCall,
        CommandKind::CloseCall,
        CommandKind::SessionToolDecision,
        CommandKind::WriteFrame,
        CommandKind::LipBatch,
        CommandKind::MouthChanged,
        CommandKind::PlayoutFinished,
        CommandKind::OpenPeer,
        CommandKind::ClosePeer,
        CommandKind::ResetReceive,
        CommandKind::DeliverRemoteAudio,
        CommandKind::SendUplinkFrame,
        CommandKind::DropBacklog,
        CommandKind::Interrupt,
        CommandKind::DispatchTool,
        CommandKind::CancelTool,
        CommandKind::AnswerTool,
        CommandKind::BudgetOutcome,
        CommandKind::WriteReservation,
        CommandKind::RunEffect,
    ];

    fn on_event(state: &mut State, event: &mut Event, now: Now, out: &mut Commands) {
        Session::on_event(&mut state.session, event, now, out);
        Pacer::on_event(&mut state.playback, event, now, out);
        LiveCall::on_event(&mut state.call, event, now, out);
        Delegation::on_event(&mut state.delegation, event, now, out);
        Tools::on_event(&mut state.tools, event, now, out);
    }

    fn on_tick(state: &mut State, now: Now, out: &mut Commands) {
        Pacer::on_tick(&mut state.playback, now, out);
        Delegation::on_tick(&mut state.delegation, now, out);
    }

    fn next_deadline(state: &State) -> Option<Duration> {
        [
            Session::next_deadline(&state.session),
            Pacer::next_deadline(&state.playback),
            Delegation::next_deadline(&state.delegation),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn check(state: &State) -> Result<(), Broken> {
        Session::check(&state.session)?;
        Pacer::check(&state.playback)?;
        LiveCall::check(&state.call)?;
        Delegation::check(&state.delegation)?;
        Tools::check(&state.tools)
    }
}
