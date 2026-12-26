//! The only comparison with the brain. Compiled in the existing context fixture.

use std::collections::BTreeSet;

use super::*;
use crate::agent::ability::{Contract, Menu, Offer};
use crate::bridge::LaunchId;
use crate::coordinator::{Arrived, LocalArrival, Served};
use crate::dispatch::{self, Route};
use crate::engines::claude_code::launch;

fn schema(offer: Offer) -> ToolSchema {
    let name = offer.tool.name;
    let schema = match offer.contract {
        Contract::ShortDraw => ToolSchema {
            name,
            description: dispatch::sent(include_str!("../../prompts/draw-short.md")),
            parameters: serde_json::from_str(include_str!("../../prompts/draw-short.json"))
                .expect("schema"),
        },
        Contract::LocalDraw => ToolSchema {
            name,
            description: include_str!("../../prompts/draw-local.md"),
            parameters: serde_json::from_str(include_str!("../../prompts/draw-local.json"))
                .expect("schema"),
        },
        Contract::Standard | Contract::McpDraft => {
            let route = if offer.contract == Contract::McpDraft {
                Route::Mcp(LaunchId(1))
            } else {
                Route::Model
            };
            dispatch::schemas(Origin::Kumo, route)
                .into_iter()
                .find(|s| s.name == name)
                .expect("parser contract")
        }
    };
    let properties = schema.parameters["properties"].as_object();
    let keys = properties
        .into_iter()
        .flat_map(|p| p.keys().map(String::as_str));
    assert_eq!(
        keys.collect::<BTreeSet<_>>(),
        offer.fields().iter().copied().collect(),
        "{name}"
    );
    schema
}

fn bytes(schemas: &[ToolSchema]) -> Vec<u8> {
    let fields: Vec<_> = schemas
        .iter()
        .map(|s| (s.name, s.description, &s.parameters))
        .collect();
    serde_json::to_vec(&fields).expect("ordered contracts")
}

fn compare(menu: Menu<'_>, actual: &[ToolSchema]) {
    let proposed: Vec<_> = menu.offers().map(schema).collect();
    if bytes(&proposed) != bytes(actual) {
        assert_eq!(proposed, actual, "different tool contracts");
        panic!("same contracts but different bytes");
    }
}

#[test]
fn cloud_offers_match_built_requests_and_the_authorized_launch() {
    use ConnectionKind::{AnthropicKey, ChatGpt, ClaudeCode};
    let mut world = world("agent-cloud");
    for main in [true, false] {
        let turn = world.run(main.then_some(world.main), "test", None);
        let origin = if main {
            Origin::Kumo
        } else {
            Origin::Task(turn.0)
        };
        for (connection, model) in [
            (ChatGpt, "gpt-6-luna"),
            (AnthropicKey, "claude-sonnet-5-6"),
            (AnthropicKey, "claude-sonnet-5-7"),
            (ClaudeCode, "claude-sonnet-5-6"),
        ] {
            let mut run = snapshot(origin, None);
            let choice = run.choice.as_mut().expect("choice");
            choice.connection = connection;
            choice.model = ModelSlug::new(model).expect("model");
            let built = world
                .build(&run, turn, Supplied::default(), BOUND)
                .expect("built");
            let tools = built.request.tools;
            let menu = Menu::Chat {
                connection,
                model,
                main,
            };
            if connection == ClaudeCode {
                compare(menu, launch::Offer::authorized(origin, &tools).schemas());
            } else {
                compare(menu, &tools);
            }
            let job = crate::jobs::title_request(&run, "test");
            compare(Menu::None, &job.tools);
            compare(
                Menu::None,
                launch::Offer::authorized(origin, &job.tools).schemas(),
            );
        }
    }
}

#[test]
fn local_offers_match_the_server_model_window_and_refusal_limit() {
    let mut world = world("agent-local");
    for main in [true, false] {
        let thread = if main {
            world.main
        } else {
            world.run(None, "test", None).0
        };
        on_local(&mut world, thread);
        let turn = local_run(&mut world, thread, "test", None);
        let mut run = local_snapshot(thread);
        if main {
            run.origin = Origin::Kumo;
        }
        for (model, size, refused) in [
            ("gemma4:12b", 32_768, 0),
            ("gemma4:12b", 32_768, 3),
            ("gemma4:12b", 32_768, 4),
            ("gemma4:12b", 1024, 0),
            ("gemma4:12b-it-q4_K_M", 32_768, 0),
            ("lfm3-vl:2b", 32_768, 0),
        ] {
            let mut served = Served::plain(model);
            served.window = Window::of(Some(size));
            let mut arrived = Arrived::default();
            arrived.set_local(
                Some(LocalArrival {
                    tag: 7,
                    endpoint: crate::connections::local::endpoint::LoopbackEndpoint::for_tests(
                        "127.0.0.1:1",
                    ),
                    model: served.name.clone(),
                    screen: false,
                    served: Some(served),
                }),
                Some(run.connection),
            );
            let mut limits = arrived.limits().expect("served");
            limits.refused_draws = refused;
            let menu = if size == 1024 || refused == 4 {
                Menu::None
            } else {
                Menu::Chat {
                    connection: ConnectionKind::LocalChat,
                    model,
                    main,
                }
            };
            let built = limited(
                &world,
                &run,
                turn,
                &crate::drawing::Digest::default(),
                limits,
            )
            .expect("built");
            compare(menu, &built.request.tools);
        }
    }
}
