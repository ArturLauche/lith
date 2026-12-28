use pipewire as pw;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(1);
const REPORT_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Application {
    pub id: String,
    pub name: String,
    pub streams: Vec<u32>,
    pub serials: Vec<u64>,
    pub stable: bool,
}

#[derive(Clone)]
struct Stream {
    node: u32,
    serial: Option<u64>,
    id: String,
    name: String,
    stable: bool,
}

/// One snapshot of the applications that are playing audio.
pub(crate) fn discover() -> Result<Vec<Application>, String> {
    let mut found = Vec::new();
    watch(|applications| {
        found = applications;
        false
    })?;
    Ok(found)
}

/// Report playing applications now and then a few times a second until `report` returns false.
pub(crate) fn watch(mut report: impl FnMut(Vec<Application>) -> bool) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|e| e.to_string())?;
    let core = context.connect_rc(None).map_err(|e| e.to_string())?;
    let registry = core.get_registry_rc().map_err(|e| e.to_string())?;
    let done = Rc::new(Cell::new(None));
    let failure = Rc::new(RefCell::new(None));
    let streams = Rc::new(RefCell::new(BTreeMap::<u32, Stream>::new()));
    // Proxies must outlive their listeners' use and are dropped when the node disappears.
    let nodes = Rc::new(RefCell::new(BTreeMap::new()));
    let finished = done.clone();
    let failed = failure.clone();
    let _core_listener = core
        .add_listener_local()
        .done(move |id, seq| {
            if id == pw::core::PW_ID_CORE {
                finished.set(Some(seq));
            }
        })
        .error(move |id, _, _, message| {
            if id == pw::core::PW_ID_CORE {
                *failed.borrow_mut() = Some(format!("PipeWire connection failed: {message}"));
            }
        })
        .register();
    let found = streams.clone();
    let bound_nodes = nodes.clone();
    let removed_streams = streams.clone();
    let removed_nodes = nodes.clone();
    let registry_weak = registry.downgrade();
    let _registry_listener = registry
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
                    let stream = Stream {
                        node: node_id,
                        serial: props
                            .get("object.serial")
                            .or(serial_fallback.as_deref())
                            .and_then(|value| value.parse().ok()),
                        stable: stable_id.is_some(),
                        id: stable_id.unwrap_or_else(|| format!("pipewire-node-{node_id}")),
                        name,
                    };
                    discovered.borrow_mut().insert(node_id, stream);
                })
                .register();
            bound_nodes.borrow_mut().insert(node_id, (listener, node));
        })
        .global_remove(move |id| {
            removed_streams.borrow_mut().remove(&id);
            removed_nodes.borrow_mut().remove(&id);
        })
        .register();
    let iterate = || {
        mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(50)));
        failure.borrow_mut().take().map_or(Ok(()), Err)
    };
    // The first round trip lists nodes and the second delivers their properties.
    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    for _ in 0..2 {
        let sequence = core.sync(0).map_err(|e| e.to_string())?;
        while done.get() != Some(sequence) {
            if Instant::now() >= deadline {
                return Err("PipeWire application discovery timed out".into());
            }
            iterate()?;
        }
    }
    while report(group(streams.borrow().values().cloned().collect())) {
        let next = Instant::now() + REPORT_INTERVAL;
        while Instant::now() < next {
            iterate()?;
        }
    }
    Ok(())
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
