use datawicket_access::{Effect, Levels};
use datawicket_core::{connection::Connection, operation::Risk};
use datawicket_runtime::AgentAccess;
use datawicket_store::{AccessLevels, Agent, NewGrant};
use gpui::{Modifiers, point, size};
use gpui_component::WindowExt;

use super::*;
use crate::{
    agents::{known::SavedLevels, rows::RowKey},
    test_world::{press_and_release, press_at_once, wait_until},
};

fn levels_of(world: &World, connection: usize) -> Levels {
    let levels = world.access().levels_of(world.connections[connection].id);
    levels.unwrap().that_apply()
}

fn has_dialog(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| window.has_active_dialog(cx))
}

fn settle(world: &World, (services, cx): (&Services, &mut VisualTestContext)) {
    cx.run_until_parked();
    world.block_on(services.saved.finish());
    cx.run_until_parked();
}

/// Down from the first row to this one.
fn go_to(page: &Entity<AgentsPage>, key: RowKey, cx: &mut VisualTestContext) {
    for _ in 0..20 {
        if page.read_with(cx, |page, _| page.pointer.selected() == Some(&key)) {
            return;
        }
        cx.simulate_keystrokes("down");
    }
    panic!("{key:?} is not on the page");
}

/// What the page shows of the first agent's connections.
fn shown_connections(services: &Services, cx: &mut VisualTestContext) -> usize {
    services.agents.read_with(cx, |agents, _| {
        agents.read().unwrap().agents[0].connections.len()
    })
}

#[gpui::test]
fn the_panel_changes_what_an_agent_sees(cx: &mut TestAppContext) {
    let world = all_environments();
    let agent = world.save_agent("helper", &[world.connections[0].id]);
    let (_, _, cx) = open_page(&world, cx);
    cx.simulate_keystrokes("tab down space");
    let both = BTreeSet::from([world.connections[0].id, world.connections[1].id]);
    wait_until(cx, |_| world.sees(agent) == both);
}

#[gpui::test]
fn the_keys_are_those_of_the_list_that_has_the_keyboard(cx: &mut TestAppContext) {
    let world = all_environments();
    world.save_agent("helper", &[]);
    let (page, _, cx) = open_page(&world, cx);
    let on_the_page = page.update_in(cx, |page, window, cx| page.keys((window, cx)));
    cx.simulate_keystrokes("tab");
    let in_the_panel = page.update_in(cx, |page, window, cx| page.keys((window, cx)));
    assert_ne!(on_the_page, in_the_panel);
}

#[gpui::test]
fn the_last_of_quick_ticks_wins(cx: &mut TestAppContext) {
    let world = all_environments();
    let agent = world.save_agent("helper", &[world.connections[0].id]);
    let (_, services, cx) = open_page(&world, cx);
    cx.simulate_keystrokes("tab");
    press_at_once(cx, "space space");
    settle(&world, (&services, cx));
    assert_eq!(world.sees(agent).len(), 1);
}

#[gpui::test]
fn a_tick_still_counts_after_a_look_at_another_agent(cx: &mut TestAppContext) {
    let world = all_environments();
    let agent = world.save_agent("a", &[world.connections[0].id]);
    let other = world.save_agent("b", &[]);
    let (page, services, cx) = open_page(&world, cx);
    cx.simulate_keystrokes("tab");
    press_at_once(cx, "space");
    page.update(cx, |page, cx| {
        page.show_agent(other, cx);
        page.show_agent(agent, cx);
    });
    press_at_once(cx, "space");
    settle(&world, (&services, cx));
    assert_eq!(world.sees(agent).len(), 1);
}

#[gpui::test]
fn a_tick_does_not_bring_an_agent_back(cx: &mut TestAppContext) {
    let world = all_environments();
    world.save_agent("helper", &[]);
    let (_, services, cx) = open_page(&world, cx);
    // The page does not hear of it.
    world.change_outside("delete from agents");
    cx.simulate_keystrokes("tab space");
    settle(&world, (&services, cx));
    assert!(world.access().agents.is_empty());
}

#[gpui::test]
fn a_change_that_is_not_saved_is_not_shown(cx: &mut TestAppContext) {
    let world = all_environments();
    let agent = world.save_agent("helper", &[world.connections[0].id]);
    let (_, services, cx) = open_page(&world, cx);
    world.refuse_changes_to("agents");
    cx.simulate_keystrokes("tab down space");
    world.block_on(services.saved.finish());
    cx.run_until_parked();
    assert_eq!(world.sees(agent).len(), 1);
    assert_eq!(shown_connections(&services, cx), 1);
}

#[gpui::test]
fn an_agent_that_is_removed_leaves_the_panel(cx: &mut TestAppContext) {
    let world = all_environments();
    let first = world.save_agent("a", &[]);
    let second = world.save_agent("b", &[]);
    let (page, _, cx) = open_page(&world, cx);
    assert_eq!(
        page.read_with(cx, |page, cx| page.shown_agent(cx)),
        Some(first)
    );
    world
        .block_on(world.backend().agents().forget(first))
        .unwrap();
    wait_until(cx, |cx| {
        page.read_with(cx, |page, cx| page.shown_agent(cx).is_none())
    });
    // Not for the one that took its place.
    cx.simulate_keystrokes("enter");
    assert_eq!(page.read_with(cx, |page, cx| page.shown_agent(cx)), None);
    cx.simulate_keystrokes("down enter");
    let shown = page.read_with(cx, |page, cx| page.shown_agent(cx));
    assert_eq!(shown, Some(second));
}

#[gpui::test]
fn what_cannot_be_read_is_not_shown_as_current(cx: &mut TestAppContext) {
    let world = all_environments();
    world.save_agent("helper", &[]);
    let (page, services, cx) = open_page(&world, cx);
    assert!(page.read_with(cx, |page, _| !page.rows.is_empty()));
    let read_again = |cx: &mut VisualTestContext| {
        let agents = &services.agents;
        agents.update(cx, |agents, cx| agents.read_again(cx));
    };
    world.change_outside("create index another on temporary_grants (up_to)");
    read_again(cx);
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.rows.is_empty()));
    assert!(
        services
            .agents
            .read_with(cx, |agents, _| agents.read().is_err())
    );

    world.change_outside("drop index another");
    read_again(cx);
    wait_until(cx, |cx| page.read_with(cx, |page, _| !page.rows.is_empty()));
}

#[gpui::test]
fn the_keyboard_sets_a_level_at_once(cx: &mut TestAppContext) {
    let world = all_environments();
    let (page, _, cx) = open_page(&world, cx);
    assert_eq!(levels_of(&world, 0).read, Effect::Allow);
    go_to(&page, RowKey::Levels(world.connections[0].id), cx);
    cx.simulate_keystrokes("right space");
    wait_until(cx, |_| levels_of(&world, 0).read == Effect::Ask);
    assert!(!has_dialog(cx));
}

#[gpui::test]
fn the_last_of_quick_levels_wins(cx: &mut TestAppContext) {
    let world = all_environments();
    let (page, services, cx) = open_page(&world, cx);
    assert_eq!(levels_of(&world, 0).read, Effect::Allow);
    go_to(&page, RowKey::Levels(world.connections[0].id), cx);
    press_at_once(cx, "right space left space");
    settle(&world, (&services, cx));
    assert_eq!(levels_of(&world, 0).read, Effect::Allow);
}

#[gpui::test]
fn a_level_is_for_the_environment_that_was_shown(cx: &mut TestAppContext) {
    let world = all_environments();
    let (page, services, cx) = open_page(&world, cx);
    go_to(&page, RowKey::Levels(world.connections[1].id), cx);
    cx.simulate_keystrokes("right right right right right right");
    world.save(Connection {
        environment: Environment::Production,
        ..world.connections[1].clone()
    });
    let before = levels_of(&world, 1);
    assert_ne!(before.high, Effect::Allow);
    // Before the page hears of it.
    press_at_once(cx, "space");
    settle(&world, (&services, cx));
    assert!(!has_dialog(cx));
    assert_eq!(levels_of(&world, 1), before);
}

#[gpui::test]
fn a_click_on_a_row_that_is_gone_does_nothing(cx: &mut TestAppContext) {
    let world = all_environments();
    let gone = world.save_agent("gone", &[]);
    let (page, services, cx) = open_page(&world, cx);
    go_to(&page, RowKey::Levels(world.connections[0].id), cx);
    cx.simulate_keystrokes("right");
    let before = levels_of(&world, 0);
    world
        .block_on(world.backend().agents().forget(gone))
        .unwrap();
    wait_until(cx, |cx| {
        page.read_with(cx, |page, cx| page.shown_agent(cx).is_none())
    });
    page.update_in(cx, |page, window, cx| {
        page.click_row(RowKey::Agent(gone), (window, cx));
    });
    settle(&world, (&services, cx));
    assert_eq!(levels_of(&world, 0), before);
}

#[gpui::test]
fn a_level_that_the_arrows_reach_is_in_view(cx: &mut TestAppContext) {
    let world = all_environments();
    let (page, _, cx) = open_page(&world, cx);
    cx.simulate_resize(size(px(880.), px(520.)));
    go_to(&page, RowKey::Levels(world.connections[0].id), cx);
    let scrolled =
        |cx: &mut VisualTestContext| page.read_with(cx, |page, _| page.sideways.offset().x);
    assert_eq!(scrolled(cx), px(0.));
    cx.simulate_keystrokes("right right right right right right right right");
    assert!(scrolled(cx) < px(0.));
}

#[gpui::test]
fn tab_passes_over_the_buttons_in_the_rows(cx: &mut TestAppContext) {
    let world = all_environments();
    let agent = world.save_agent("a", &[]);
    let blocked = world.save_agent("b", &[]);
    let blocking = Agent {
        blocked: true,
        ..world.access().agent(blocked).unwrap().clone()
    };
    let agents = Agents::new(world.store.clone());
    world.block_on(agents.save(blocking)).unwrap();
    let (page, _, cx) = open_page(&world, cx);
    go_to(&page, RowKey::BlockedHead, cx);
    cx.simulate_keystrokes("right tab");
    press_and_release(cx, "space");
    // The panel has the keyboard.
    wait_until(cx, |_| world.sees(agent).len() == 1);
    assert!(world.access().agent(blocked).unwrap().blocked);
}

#[gpui::test]
fn production_is_only_opened_up_after_a_question(cx: &mut TestAppContext) {
    let world = all_environments();
    let before = levels_of(&world, 2);
    assert_ne!(before.change, Effect::Allow);
    let (page, services, cx) = open_page(&world, cx);
    go_to(&page, RowKey::Levels(world.connections[2].id), cx);
    cx.simulate_keystrokes("right right right enter");
    wait_until(cx, has_dialog);
    // Too early to have been read.
    cx.simulate_keystrokes("tab");
    press_and_release(cx, "enter");
    world.block_on(services.saved.finish());
    assert!(has_dialog(cx));
    assert_eq!(levels_of(&world, 2), before);

    cx.executor().advance_clock(A_WHILE);
    press_and_release(cx, "enter");
    wait_until(cx, |cx| !has_dialog(cx));
    wait_until(cx, |_| levels_of(&world, 2).change == Effect::Allow);
}

/// Before the page shows the denial.
#[gpui::test]
fn production_is_not_opened_up_again_without_a_question(cx: &mut TestAppContext) {
    let world = all_environments();
    let connection = world.connections[2].id;
    let levels = Levels {
        change: Effect::Allow,
        ..levels_of(&world, 2)
    };
    let connections = datawicket_store::Connections::new(world.store.clone());
    let open = connections.set_levels(AccessLevels { connection, levels });
    world.block_on(open).unwrap();
    let (page, services, cx) = open_page(&world, cx);
    go_to(&page, RowKey::Levels(connection), cx);
    press_at_once(cx, "right right right right right space left left space");
    wait_until(cx, has_dialog);
    settle(&world, (&services, cx));
    assert_eq!(levels_of(&world, 2).change, Effect::Deny);
}

/// A sheet can go away at any time, such as when its program leaves.
#[gpui::test]
fn a_return_for_a_connect_sheet_does_not_open_up_production(cx: &mut TestAppContext) {
    let world = all_environments();
    let before = levels_of(&world, 2);
    let (page, services, cx) = open_page(&world, cx);
    go_to(&page, RowKey::Levels(world.connections[2].id), cx);
    cx.simulate_keystrokes("right right right enter");
    wait_until(cx, has_dialog);
    let program = world.program(signed("helper"));
    let asks = |cx: &mut VisualTestContext| {
        let asking = services.asking.clone();
        asking.read_with(cx, |asking, _| asking.to_show().is_some())
    };
    wait_until(cx, asks);
    cx.executor().advance_clock(A_WHILE);
    cx.run_until_parked();
    drop(program);
    wait_until(cx, |cx| !asks(cx));
    cx.simulate_keystrokes("tab");
    press_and_release(cx, "enter");
    settle(&world, (&services, cx));
    assert!(has_dialog(cx));
    assert_eq!(levels_of(&world, 2), before);
}

#[gpui::test]
fn a_second_return_does_not_open_up_production(cx: &mut TestAppContext) {
    let world = all_environments();
    let before = levels_of(&world, 2);
    let (page, services, cx) = open_page(&world, cx);
    go_to(&page, RowKey::Levels(world.connections[2].id), cx);
    cx.simulate_keystrokes("right right right enter");
    wait_until(cx, has_dialog);
    cx.executor().advance_clock(A_WHILE);
    press_and_release(cx, "enter");
    world.block_on(services.saved.finish());
    assert_eq!(levels_of(&world, 2), before);
}

#[gpui::test]
fn levels_changed_outside_can_be_set_again(cx: &mut TestAppContext) {
    let world = all_environments();
    let id = world.connections[0].id;
    world.change_outside(
        "update access_levels set read = 'allow', change = 'allow', high = 'allow'",
    );
    assert_eq!(
        world.access().levels_of(id),
        Some(SavedLevels::ChangedOutside)
    );
    let (page, _, cx) = open_page(&world, cx);
    go_to(&page, RowKey::ChangedLevels(id), cx);
    cx.simulate_keystrokes("enter");
    let strict = SavedLevels::Set(SavedLevels::ChangedOutside.that_apply());
    wait_until(cx, |_| world.access().levels_of(id) == Some(strict));
}

#[gpui::test]
fn choosing_what_is_set_already_leaves_temporary_access(cx: &mut TestAppContext) {
    let world = all_environments();
    let connection = world.connections[1].id;
    let agent = world.save_agent("helper", &[connection]);
    let levels = levels_of(&world, 1);
    let grant = NewGrant {
        agent,
        connection: world.connections[1].clone(),
        up_to: Risk::Change,
        until: OffsetDateTime::now_utc() + Duration::from_secs(600),
    };
    let agents = Agents::new(world.store.clone());
    world.block_on(agents.save_temporary_grant(grant)).unwrap();
    let (page, services, cx) = open_page(&world, cx);
    go_to(&page, RowKey::Levels(connection), cx);
    assert_eq!(levels.read, Effect::Allow);
    cx.simulate_keystrokes("space");
    world.block_on(services.saved.finish());
    assert_eq!(world.access().grants.len(), 1);
    cx.simulate_keystrokes("right space");
    wait_until(cx, |_| world.access().grants.is_empty());
}

#[gpui::test]
fn agents_are_paused_and_resumed(cx: &mut TestAppContext) {
    let world = all_environments();
    let (page, _, cx) = open_page(&world, cx);
    for access in [AgentAccess::Paused, AgentAccess::On] {
        page.update(cx, |page, cx| page.pause(access, cx));
        wait_until(cx, |cx| {
            page.read_with(cx, |page, cx| page.access(cx).unwrap().access == access)
        });
    }
}

#[gpui::test]
fn a_click_on_an_agent_shows_it(cx: &mut TestAppContext) {
    let world = all_environments();
    world.save_agent("a", &[]);
    let second = world.save_agent("b", &[]);
    let (page, _, cx) = open_page(&world, cx);
    // In the second row below the head of the table.
    cx.simulate_click(point(px(300.), px(190.)), Modifiers::none());
    let shown = page.read_with(cx, |page, cx| page.shown_agent(cx));
    assert_eq!(shown, Some(second));
}

#[gpui::test]
fn a_locked_connection_only_offers_read_permissions(cx: &mut TestAppContext) {
    let world = all_environments();
    let mut saved = world.connections[0].clone();
    saved.read_only = true;
    world.save(saved);
    let (page, services, cx) = open_page(&world, cx);
    let before = levels_of(&world, 0);
    go_to(&page, RowKey::Levels(world.connections[0].id), cx);
    cx.simulate_keystrokes("right right right right space");
    settle(&world, (&services, cx));
    assert_eq!(
        levels_of(&world, 0),
        Levels {
            read: Effect::Deny,
            ..before
        }
    );
}

#[gpui::test]
fn crossing_a_locked_row_keeps_the_chosen_permission_column(cx: &mut TestAppContext) {
    use crate::test_world::connection;
    let world = World::of(vec![
        connection(Environment::Development),
        Connection {
            position: 1,
            read_only: true,
            ..connection(Environment::Staging)
        },
        Connection {
            position: 2,
            ..connection(Environment::Production)
        },
    ]);
    let (page, services, cx) = open_page(&world, cx);
    let before = levels_of(&world, 2);
    go_to(&page, RowKey::Levels(world.connections[0].id), cx);
    cx.simulate_keystrokes("right right right right right");
    go_to(&page, RowKey::Levels(world.connections[1].id), cx);
    go_to(&page, RowKey::Levels(world.connections[2].id), cx);
    cx.simulate_keystrokes("space");
    settle(&world, (&services, cx));
    assert_eq!(
        levels_of(&world, 2),
        Levels {
            change: Effect::Deny,
            ..before
        }
    );
}

#[test]
fn a_writer_grant_adds_reads_only_when_the_reader_already_allows_them() {
    use crate::agents::GrantScope;
    use datawicket_core::connection::{Reader, ReaderSource};

    let world = World::new(&[Environment::Production, Environment::Production]);
    let mut access = world.access();
    let mut writer = world.connections[0].clone();
    let reader = world.connections[1].id;
    assert_eq!(
        access.grant_scope(&writer),
        Some(GrantScope::ReadsAndChanges)
    );
    writer.target.reader = Some(Reader {
        source: ReaderSource::Saved(reader),
        fallback: false,
    });
    for (read, expected) in [
        (Effect::Ask, GrantScope::WriterChanges),
        (Effect::Deny, GrantScope::WriterChanges),
        (Effect::Allow, GrantScope::WriterReadsAndChanges),
    ] {
        let levels = Levels {
            read,
            ..Levels::for_environment(Environment::Production)
        };
        access.levels.insert(reader, SavedLevels::Set(levels));
        assert_eq!(access.grant_scope(&writer), Some(expected));
    }
    access.levels.remove(&reader);
    assert_eq!(access.grant_scope(&writer), None);
}
