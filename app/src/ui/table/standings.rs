use nsh_core::prelude::*;

use super::super::style::{accent, button, ink, muted, panel, panel_border};
use super::super::text::{HOST_ENDED_TABLE, first_name};
use super::{Ctx, model};
use crate::session::{Intent, Status};

pub fn final_view(ctx: Ctx) -> impl IntoElement {
    let rows = move || {
        ctx.read(|_, v| model::standings(v.kind, &v.totals))
            .unwrap_or_default()
    };
    let controller = ctx.controller;
    scroll().flex_1().child(
        view()
            .w_full()
            .max_w(px(720.0))
            .self_center()
            .p_4()
            .gap_4()
            .child(
                text("Final standings")
                    .text_2xl()
                    .font_weight(FontWeight::BLACK)
                    .text_color(ink),
            )
            .child(when(
                move || matches!(controller.status.get(), Status::Closed),
                || text(HOST_ENDED_TABLE).text_sm().text_color(muted),
            ))
            .child(view().gap_2().children(rows().into_iter().map(|row| {
                let name = first_name(&ctx.name(row.seat)).to_owned();
                view()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded_lg()
                    .bg(panel)
                    .border_1()
                    .border_color(if row.place == 1 {
                        accent()
                    } else {
                        panel_border()
                    })
                    .child(
                        text(format!("{}", row.place))
                            .font_weight(FontWeight::BLACK)
                            .text_color(accent),
                    )
                    .child(
                        text(name)
                            .flex_1()
                            .font_weight(FontWeight::BOLD)
                            .text_color(ink),
                    )
                    .child(
                        text(row.total.to_string())
                            .font_family("monospace")
                            .tabular_nums()
                            .text_color(ink),
                    )
            })))
            .child(breakdown(ctx))
            .child(button(
                "Leave table",
                true,
                || true,
                move || controller.send(Intent::End),
            )),
    )
}

fn breakdown(ctx: Ctx) -> impl IntoElement {
    let table = ctx
        .read(|snap, v| {
            let header: Vec<String> = (0..v.seats)
                .map(|i| {
                    first_name(&super::name_of(snap, cards_core::Seat::from_index(i))).to_owned()
                })
                .collect();
            (header, v.round_scores.clone())
        })
        .unwrap_or_default();
    let (header, rounds) = table;
    view()
        .gap_1()
        .child(grid_row("Round".to_owned(), header, true))
        .children(rounds.into_iter().enumerate().map(|(i, scores)| {
            grid_row(
                (i + 1).to_string(),
                scores.iter().map(i32::to_string).collect(),
                false,
            )
        }))
}

fn grid_row(label: String, cells: Vec<String>, head: bool) -> impl IntoElement {
    let weight = if head {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    view()
        .flex_row()
        .gap_2()
        .child(text(label).w(px(48.0)).text_xs().text_color(muted))
        .children(cells.into_iter().map(move |c| {
            text(c)
                .flex_1()
                .text_xs()
                .font_weight(weight)
                .font_family("monospace")
                .text_color(ink)
        }))
}

#[cfg(test)]
mod tests {
    use cards_core::{GameKind, Phase, Rng, Seat, Table, ai};
    use cards_net::{Occupant, SeatInfo, Snapshot, Stage};
    use nsh_core::element::Root;
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    use super::*;
    use crate::session::{Controller, Role};

    #[component]
    fn FinishedGuestTable() -> impl IntoElement {
        let controller = Controller::start();
        let kind = GameKind::OhWell;
        let mut table = Table::new(kind, 3, 7).unwrap();
        let mut rng = Rng::new(5);
        while table.phase() != Phase::GameOver {
            if table.phase() == Phase::RoundOver {
                table.start_next_round().unwrap();
            } else {
                let actor = table.actor().unwrap();
                let action = ai::choose(&table.view(actor), &mut rng).unwrap();
                table.apply(actor, action).unwrap();
            }
        }
        let you = Seat(1);
        controller.role.set(Some(Role::Guest));
        controller.status.set(Status::Online);
        controller.snapshot.set(Some(Snapshot {
            seq: 1,
            kind,
            capacity: 3,
            you,
            roster: ["Host", "Alice", "Bob"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| SeatInfo {
                    seat: Seat::from_index(index),
                    name: name.into(),
                    occupant: if index == 0 {
                        Occupant::Host
                    } else {
                        Occupant::Guest
                    },
                    connected: true,
                    autoplay: false,
                })
                .collect(),
            stage: Stage::Playing {
                view: Box::new(table.view(you)),
                events: Vec::new(),
            },
        }));
        view()
            .flex_1()
            .flex_col()
            .child(crate::ui::root(controller))
            .child(button(
                "End from host",
                false,
                || true,
                move || controller.status.set(Status::Closed),
            ))
    }

    #[test]
    fn host_closure_is_visible_without_leaving_final_standings() {
        let mut app = Headless::start(EngineConfig::new(Root::of::<FinishedGuestTable>())).unwrap();
        app.wait_for("label:Final standings ->").unwrap();
        app.press("label:Final standings ->").unwrap();
        app.wait_for("text:Final standings").unwrap();
        assert!(!app.shows("The host ended this table."));

        app.press("label:End from host").unwrap();
        app.wait_for("text:The host ended this table.").unwrap();
        assert!(app.shows("Final standings"));
        assert!(app.shows("Alice"));
    }
}
