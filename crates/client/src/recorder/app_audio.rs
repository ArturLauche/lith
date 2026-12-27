use pipewire as pw;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Application {
    pub id: String,
    pub name: String,
    pub streams: Vec<u32>,
    pub serials: Vec<u64>,
    pub stable: bool,
}

struct Stream {
    node: u32,
    serial: Option<u64>,
    id: String,
    name: String,
    stable: bool,
}

pub(crate) fn discover() -> Result<Vec<Application>, String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|e| e.to_string())?;
    let core = context.connect_rc(None).map_err(|e| e.to_string())?;
    let registry = core.get_registry_rc().map_err(|e| e.to_string())?;
    let pending = Rc::new(Cell::new(None));
    let done = Rc::new(Cell::new(false));
    let streams = Rc::new(RefCell::new(Vec::new()));
    let finished = done.clone();
    let sync_sequence = pending.clone();
    let core_listener = core
        .add_listener_local()
        .done(move |id, seq| {
            if id == pw::core::PW_ID_CORE && sync_sequence.get() == Some(seq) {
                finished.set(true);
            }
        })
        .register();
    let nodes = Rc::new(RefCell::new(Vec::new()));
    let found = streams.clone();
    let bound_nodes = nodes.clone();
    let registry_weak = registry.downgrade();
    let registry_listener = registry
        .add_listener_local()
        .global(move |global| {
            if global.type_ != pw::types::ObjectType::Node {
                return;
            }
            let Some(props) = global.props.as_ref() else {
                return;
            };
            if props.get("media.class") != Some("Stream/Output/Audio") {
                return;
            }
            let Some(registry) = registry_weak.upgrade() else {
                return;
            };
            let Ok(node) = registry.bind::<pw::node::Node, _>(global) else {
                return;
            };
            let node_id = global.id;
            let serial_fallback = props.get("object.serial").map(str::to_owned);
            let discovered = found.clone();
            let listener = node
                .add_listener_local()
                .info(move |info| {
                    let Some(props) = info.props() else {
                        return;
                    };
                    if props.get("media.class") != Some("Stream/Output/Audio") {
                        return;
                    }
                    let name = props
                        .get("application.name")
                        .or_else(|| props.get("media.name"))
                        .unwrap_or("Unknown application")
                        .to_owned();
                    let stable_id = props
                        .get("application.id")
                        .or_else(|| props.get("application.process.binary"))
                        .filter(|id| !id.trim().is_empty())
                        .map(str::to_owned);
                    let id = stable_id
                        .clone()
                        .unwrap_or_else(|| format!("pipewire-node-{node_id}"));
                    let serial = props
                        .get("object.serial")
                        .or(serial_fallback.as_deref())
                        .and_then(|value| value.parse().ok());
                    discovered.borrow_mut().push(Stream {
                        node: info.id(),
                        serial,
                        id,
                        name,
                        stable: stable_id.is_some(),
                    });
                })
                .register();
            bound_nodes.borrow_mut().push((node, listener));
        })
        .register();
    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    let mut sync_round = 0;
    loop {
        let sequence = core.sync(0).map_err(|e| e.to_string())?;
        pending.set(Some(sequence));
        done.set(false);
        while !done.get() && Instant::now() < deadline {
            mainloop
                .loop_()
                .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(50)));
        }
        if !done.get() {
            break;
        }
        if sync_round == 1 {
            break;
        }
        sync_round = 1;
    }
    drop((registry_listener, core_listener));
    drop(nodes);
    if sync_round != 1 || !done.get() {
        return Err("PipeWire application discovery timed out".into());
    }
    Ok(group(streams.take()))
}

fn group(streams: Vec<Stream>) -> Vec<Application> {
    let mut groups = BTreeMap::<(bool, String), Application>::new();
    for stream in streams {
        let application = groups
            .entry((stream.stable, stream.id.clone()))
            .or_insert_with(|| Application {
                id: stream.id,
                name: stream.name,
                streams: Vec::new(),
                serials: Vec::new(),
                stable: stream.stable,
            });
        application.streams.push(stream.node);
        if let Some(serial) = stream.serial {
            application.serials.push(serial);
        }
    }
    for application in groups.values_mut() {
        application.streams.sort_unstable();
        application.streams.dedup();
        application.serials.sort_unstable();
        application.serials.dedup();
    }
    groups.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_multiple_streams_by_stable_application_identity() {
        let apps = group(vec![
            Stream {
                node: 21,
                serial: Some(121),
                id: "firefox".into(),
                name: "Firefox video".into(),
                stable: true,
            },
            Stream {
                node: 22,
                serial: Some(122),
                id: "firefox".into(),
                name: "Firefox music".into(),
                stable: true,
            },
            Stream {
                node: 23,
                serial: Some(123),
                id: "discord".into(),
                name: "Discord".into(),
                stable: true,
            },
        ]);
        assert_eq!(apps.len(), 2);
        let firefox = apps.iter().find(|app| app.id == "firefox").unwrap();
        assert_eq!(firefox.streams, [21, 22]);
        assert_eq!(firefox.serials, [121, 122]);
        assert!(firefox.stable);
        assert_eq!(firefox.name, "Firefox video");
    }

    #[test]
    fn stable_identity_does_not_merge_with_ephemeral_fallback() {
        let apps = group(vec![
            Stream {
                node: 21,
                serial: Some(121),
                id: "pipewire-node-21".into(),
                name: "Named application".into(),
                stable: true,
            },
            Stream {
                node: 22,
                serial: Some(122),
                id: "pipewire-node-21".into(),
                name: "Anonymous application".into(),
                stable: false,
            },
        ]);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps.iter().filter(|app| app.stable).count(), 1);
        assert_eq!(apps.iter().filter(|app| !app.stable).count(), 1);
    }

    #[test]
    #[ignore = "requires a live PipeWire session"]
    fn live_pipewire_registry_discovery_connects() {
        assert!(discover().is_ok());
    }
}
