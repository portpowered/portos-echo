use super::{World, action, gallery, world};
use crate::bridge_a2ui::wakes::{STOP, TimerWatch};
use echo_screen_contract::a2ui::ClientMessage;
use serde_json::{Value, json};

fn tiles(replay: &Value) -> Vec<(String, String)> {
    replay["createSurface"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|component| component["component"] == "Timer")
        .map(|component| {
            (
                component["id"].as_str().unwrap().into(),
                component["label"].as_str().unwrap().into(),
            )
        })
        .collect()
}

fn stop(surface: &str, component: &str) -> ClientMessage {
    let ClientMessage::Action(mut action) = action(STOP, surface, &json!({"id":"w_2"})) else {
        unreachable!();
    };
    action.source_component_id = component.into();
    ClientMessage::Action(action)
}

fn assert_routes(world: &World) {
    let routes: Vec<_> = world
        .rows("a2ui.action")
        .iter()
        .map(|row| row["routed"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(routes, ["refused", "refused", "refused", "bridge", "refused", "bridge"]);
}

#[tokio::test(start_paused = true)]
async fn screen_stop_action_stops_loop() {
    let stops = crate::bridge_wake::cron::with_loop_fixture(async |_, timers, voice, port, inbox| {
        let world = world(300).await;
        world.a2ui.attach_timers(Some(timers.clone()), Some(voice.clone()));
        world.a2ui.attach_voice(voice.clone());
        let mut watch = TimerWatch::new(world.a2ui.inner.timer_owner.borrow().clone().unwrap());
        let call = async |name, args| {
            let run = Some(port.token());
            timers.runner_tool(name, &args, run).await.unwrap().unwrap().content
        };
        let alarm = json!({"label":"Alarm","every_seconds":15,"prompt":"Synthetic","max_fires":1});
        assert_eq!(call("start_loop", alarm).await["id"], "w_1");
        assert_eq!(
            call("set_timer", json!({"label":"Tea","in_seconds":120})).await["id"],
            "w_2"
        );
        world.a2ui.sync_timers(Some(&mut watch)).await;
        let standalone = world.served_replay().await;
        let old_surface = standalone["createSurface"]["surfaceId"].as_str().unwrap();
        let old_loop = &tiles(&standalone)[0].0;

        assert_eq!(
            world.render(gallery("pandas")).await,
            (json!({"surface_id":"pandas"}), false)
        );
        let projected = tiles(&world.served_replay().await);
        assert_eq!(
            projected.iter().map(|(_, label)| label.as_str()).collect::<Vec<_>>(),
            ["Alarm", "Tea"]
        );
        let (loop_id, timer_id) = (&projected[0].0, &projected[1].0);
        for stale in [
            stop(old_surface, old_loop),
            stop("pandas", old_loop),
            stop("pandas", "p0"),
        ] {
            world.a2ui.received(stale).await;
        }
        assert_eq!(tiles(&world.served_replay().await), projected);
        tokio::time::advance(std::time::Duration::from_secs(15)).await;
        let _ = crate::bridge_wake::cron::poll_loop_fixture(&timers, &voice);
        world.a2ui.sync_timers(Some(&mut watch)).await;
        assert_eq!(tiles(&world.served_replay().await), projected);
        world.a2ui.received(stop("pandas", loop_id)).await;
        world.a2ui.received(stop("pandas", loop_id)).await;
        world.a2ui.sync_timers(Some(&mut watch)).await;
        let surviving = world.served_replay().await;
        assert_eq!(tiles(&surviving), [(timer_id.clone(), "Tea".into())]);
        assert_eq!(surviving["createSurface"]["dataModel"], json!({"title":"Red pandas"}));
        assert_eq!(port.loop_hold(), None);
        world.a2ui.received(stop("pandas", timer_id)).await;
        world.a2ui.sync_timers(Some(&mut watch)).await;
        assert_eq!(tiles(&world.served_replay().await).len(), 0);
        assert_eq!(call("list_wakes", json!({})).await, json!({"wakes":[]}));
        assert!(inbox.take().is_none());
        assert_routes(&world);
    })
    .await
    .unwrap();
    assert_eq!(stops, [("w_1".into(), "screen".into())]);
}
