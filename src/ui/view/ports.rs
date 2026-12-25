//! The ports component (see `crate::ports`): a row for each port a program listens on, its number, TCP or UDP, the
//! program, and how many connections it has open, scrolled through by the wheel; and the card beside what they are
//! drawn in, of the one the pointer rests on (see `ui::hover_card`): the program's file, its process, where the port is
//! reached from and the connections open to it now. It only shows: nothing is closed or stopped from here.

use super::super::canvas::{fitted, Align, Canvas, Font};
use super::super::text::Lang;
use super::{plate_round, scroll_bar, Block, Hit, HitBox, Lane, List, Scene, FACT_GAP, GLASS_ROW_ROUND, HEAD, LINE};
use super::super::canvas::Point;
use super::super::icons::Icon;
use crate::reading::{PortSample, Reach};
use std::sync::atomic::{AtomicBool, Ordering};

/// A row's height, and how far its plate reaches past the lane's words at each end.
pub(super) const ROW: f32 = 24.0;
const REACH: f32 = 6.0;
/// The port's room, the protocol's after it.
const PORT_W: f32 = 50.0;
const PROTOCOL_W: f32 = 34.0;
/// The connections told at most on a port's card.
const CONNECTIONS_TOLD: usize = 8;

/// What names a port's row, its card and its press: its number, its protocol and its process.
pub fn key_of(port: &PortSample) -> u64 {
    (port.port as u64) << 33 | (port.udp as u64) << 32 | port.pid as u64
}

/// A row: a port's (as it is keyed, see `key_of`: its number, its protocol, the program, and its connections said), or
/// the one the services' ports are folded under (what it says, how many it says there are, and whether they show).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) enum Row {
    Port { key: u64, port: String, protocol: &'static str, name: String, connections: String },
    Services { said: String, count: String, shown: bool },
}

/// Whether the services' ports show under their row, in every window alike (folded as Glance starts).
static SERVICES_SHOWN: AtomicBool = AtomicBool::new(false);

/// The services' ports shown under their row, or folded again.
pub fn toggle_services() {
    SERVICES_SHOWN.fetch_xor(true, Ordering::Relaxed);
}

/// How many rows `ports` have folded: a row for each program's port, and one for the services' together.
pub fn listed(ports: &[PortSample]) -> usize {
    ports.iter().filter(|port| !port.service).count() + ports.iter().any(|port| port.service) as usize
}

/// A program's name as a row shows it: its file's without `.exe`, or its process's number where it has none.
fn named(port: &PortSample, lang: Lang) -> String {
    match port.name.strip_suffix(".exe").unwrap_or(&port.name) {
        "" if port.pid == 4 => "System".into(),
        "" => match lang {
            Lang::Zh => format!("进程 {}", port.pid),
            Lang::En => format!("Process {}", port.pid),
        },
        name => name.into(),
    }
}

fn connections_said(count: u16, lang: Lang) -> String {
    match (count, lang) {
        (0, _) => String::new(),
        (_, Lang::Zh) => format!("{count} 个连接"),
        (1, Lang::En) => "1 connection".into(),
        (_, Lang::En) => format!("{count} connections"),
    }
}

/// The rows of `ports`: the programs' first, the services' after (as a service's are of no program the user runs: the
/// system's own, and those started with it), folded under a row of their own unless it was pressed to show them.
pub(super) fn rows(ports: &[PortSample], lang: Lang) -> Vec<Row> {
    let row = |port: &PortSample| Row::Port { key: key_of(port), port: port.port.to_string(), protocol: if port.udp { "UDP" } else { "TCP" }, name: named(port, lang), connections: connections_said(port.connections, lang) };
    let mut rows: Vec<Row> = ports.iter().filter(|port| !port.service).map(row).collect();
    let services: Vec<&PortSample> = ports.iter().filter(|port| port.service).collect();
    if !services.is_empty() {
        let shown = SERVICES_SHOWN.load(Ordering::Relaxed);
        let count = match lang {
            Lang::Zh => format!("{} 个端口", services.len()),
            Lang::En if services.len() == 1 => "1 port".into(),
            Lang::En => format!("{} ports", services.len()),
        };
        rows.push(Row::Services { said: lang.pick("服务", "Services").into(), count, shown });
        if shown {
            rows.extend(services.into_iter().map(row));
        }
    }
    rows
}

/// What the lane's head says at its end: how many ports are listened on.
pub(super) fn counted(ports: Option<&Vec<PortSample>>, lang: Lang) -> String {
    match (ports.map(Vec::len), lang) {
        (None, _) => lang.pick("正在读取", "Reading").into(),
        (Some(count), Lang::Zh) => format!("正在监听 {count} 个"),
        (Some(1), Lang::En) => "1 listening".into(),
        (Some(count), Lang::En) => format!("{count} listening"),
    }
}

/// The rows from (`left`, `top`), `width` across, `visible` of them in view, scrolled through past them.
pub(super) fn paint(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), rows: &[Row], visible: usize, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let tall = visible as f32 * ROW;
    let most = rows.len().saturating_sub(visible) as f32 * ROW;
    let scroll = scene.scrolls.at(List::Ports).clamp(0.0, most);
    let bold = Font { weight: 600.0, ..theme.small };
    let tiny = Font { size: theme.small.size - 1.0, ..theme.small };
    frame.clip(left - REACH, top, width + 2.0 * REACH, tall);
    for (at, row) in rows.iter().enumerate() {
        let y = top + at as f32 * ROW - scroll;
        if y + ROW < top || y > top + tall {
            continue;
        }
        let hit = match row {
            Row::Port { key, .. } => Hit::Port(*key),
            Row::Services { .. } => Hit::PortServices,
        };
        let lit = scene.lit(hit);
        if lit > 0.0 {
            frame.fill_rounded(theme.hover.alpha(lit), left - REACH, y, width + 2.0 * REACH, ROW, plate_round(theme, GLASS_ROW_ROUND, 0.0));
        }
        // (Its part in view alone: the rest is under the lane's edge. Not past the words' end, where the bar is pressed.)
        let (from, till) = (y.max(top), (y + ROW).min(top + tall));
        if till > from {
            hits.push((left - REACH, from, width + REACH, till - from, hit));
        }
        // (All on the line of the program's name, centred in the row: each font's words on its foot, not each centred
        // apart, which put words of different faces and sizes a little above or below one another.)
        let foot = frame.line_in(theme.small, y, ROW) + frame.baseline(theme.small).0;
        let on_foot = |font: Font| foot - frame.baseline(font).0;
        let (port, protocol, name, connections) = match row {
            Row::Port { key, port, protocol, name, connections } => {
                frame.key(&format!("ports.{key}"));
                (port, *protocol, name, connections)
            }
            // The services' row: a chevron where the ports' numbers are, saying they are folded or not, what they are, and
            // how many.
            Row::Services { said, count, shown } => {
                frame.key("ports.services");
                frame.icon(if *shown { Icon::ChevronDown } else { Icon::ChevronRight }, Point { x: left + 6.0, y: y + ROW / 2.0 }, 12.0, theme.text3);
                frame.text(said, theme.small, theme.text2.mix(theme.text, lit), left + 18.0, on_foot(theme.small), width - 18.0, Align::Start);
                frame.text(count, tiny, theme.text3, left, on_foot(tiny), width, Align::End);
                continue;
            }
        };
        frame.text(port, bold, theme.text, left, on_foot(bold), PORT_W, Align::Start);
        frame.text(protocol, tiny, theme.text3, left + PORT_W, on_foot(tiny), PROTOCOL_W, Align::Start);
        let said_w = if connections.is_empty() { 0.0 } else { frame.measure(connections, tiny) + 10.0 };
        frame.text(connections, tiny, theme.text2, left, on_foot(tiny), width, Align::End);
        let name_left = left + PORT_W + PROTOCOL_W;
        let room = (width - PORT_W - PROTOCOL_W - said_w).max(0.0);
        frame.text(&fitted(frame, name, theme.small, room), theme.small, theme.text2.mix(theme.text, lit), name_left, on_foot(theme.small), room, Align::Start);
    }
    frame.unclip();
    if most > 0.0 {
        hits.push((left, top, width, tall, Hit::List(List::Ports, most.to_bits())));
    }
    scroll_bar(frame, theme, List::Ports, (left, top, width, tall), scroll, most, hits);
}

/// What the card of a port tells: the program, its file, its process, where the port is reached from, and the
/// connections open to it now (with how many more there are).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) struct Card {
    name: String,
    path: String,
    facts: Vec<(String, String)>,
    connections: Vec<(String, String)>,
    more: usize,
}

/// The card of the port the row keyed `key` is of, as this PC's ports are now: none where it is gone.
pub fn card(scene: &Scene, key: u64) -> Option<Lane> {
    let port = scene.history.last()?.ports.as_ref()?.iter().find(|port| key_of(port) == key)?.clone();
    let lang = scene.lang;
    let path = crate::ports::path_of(port.pid).unwrap_or_else(|| lang.pick("Windows 系统", "Windows").into());
    let open = if port.udp { Vec::new() } else { crate::ports::connections(port.port, port.pid) };
    Some(Lane { id: "ports".into(), blocks: vec![Block::PortCard(card_of(&port, path, &open, lang))], ink: scene.theme.ink("ports") })
}

pub(super) fn card_of(port: &PortSample, path: String, open: &[(String, bool)], lang: Lang) -> Card {
    let protocol = if port.udp { "UDP" } else { "TCP" };
    let reach = match (&port.reach, lang) {
        (Reach::Everywhere, Lang::Zh) => "监听所有地址".to_string(),
        (Reach::Everywhere, Lang::En) => "on every address".to_string(),
        (Reach::ThisPc, Lang::Zh) => "仅本机可连接".to_string(),
        (Reach::ThisPc, Lang::En) => "on this PC only".to_string(),
        (Reach::Address(address), Lang::Zh) => format!("监听 {address}"),
        (Reach::Address(address), Lang::En) => format!("on {address}"),
    };
    let facts = vec![
        (lang.pick("进程号", "Process ID").to_string(), port.pid.to_string()),
        (
            match lang {
                Lang::Zh => format!("{protocol} 端口 {}", port.port),
                Lang::En => format!("{protocol} port {}", port.port),
            },
            reach,
        ),
    ];
    let state = |established: bool| if established { lang.pick("已建立", "Established") } else { lang.pick("正在关闭", "Closing") }.to_string();
    let connections: Vec<(String, String)> = open.iter().take(CONNECTIONS_TOLD).map(|(from, established)| (from.clone(), state(*established))).collect();
    Card { name: named(port, lang), path, facts, more: open.len().saturating_sub(CONNECTIONS_TOLD), connections }
}

/// Over the facts, under the path; over the connections.
const PART: f32 = 8.0;

impl Card {
    pub(super) fn height(&self) -> f32 {
        let head = HEAD + 2.0 + LINE + PART;
        let facts = self.facts.len() as f32 * (LINE + FACT_GAP);
        let connections = if self.connections.is_empty() { 0.0 } else { PART + LINE + (self.connections.len() + (self.more > 0) as usize) as f32 * (LINE + FACT_GAP) };
        head + facts + connections
    }

    pub(super) fn paint(&self, frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32)) {
        let theme = scene.theme;
        frame.key("ports.card.name");
        frame.text(&fitted(frame, &self.name, theme.title, width), theme.title, theme.text, left, top + (HEAD - theme.title.size) / 2.0 - 1.0, width, Align::Start);
        let mut y = top + HEAD + 2.0;
        frame.key("ports.card.path");
        frame.text(&super::super::canvas::fitted_middle(frame, &self.path, theme.small, width), theme.small, theme.text3, left, y, width, Align::Start);
        y += LINE + PART;
        for (at, (name, value)) in self.facts.iter().enumerate() {
            frame.key(&format!("ports.card.fact.{at}"));
            frame.text(name, theme.small, theme.text2, left, y, width, Align::Start);
            frame.text(value, theme.small, theme.text, left, y, width, Align::End);
            y += LINE + FACT_GAP;
        }
        if self.connections.is_empty() {
            return;
        }
        y += PART;
        frame.key("ports.card.connections");
        frame.text(scene.lang.pick("当前连接", "Connections"), theme.small, theme.text3, left, y, width, Align::Start);
        y += LINE;
        for (at, (from, state)) in self.connections.iter().enumerate() {
            frame.key(&format!("ports.card.connection.{at}"));
            frame.text(from, theme.small, theme.text, left, y + FACT_GAP, width, Align::Start);
            frame.text(state, theme.small, theme.text2, left, y + FACT_GAP, width, Align::End);
            y += LINE + FACT_GAP;
        }
        if self.more > 0 {
            let more = match scene.lang {
                Lang::Zh => format!("另有 {} 个", self.more),
                Lang::En => format!("{} more", self.more),
            };
            frame.text(&more, theme.small, theme.text3, left, y + FACT_GAP, width, Align::Start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(port: u16, udp: bool, pid: u32, name: &str, connections: u16) -> PortSample {
        PortSample { port, udp, pid, name: name.into(), reach: Reach::Everywhere, connections, service: pid == 4 }
    }

    #[test]
    fn a_port_s_row_and_card_say_what_listens() {
        // (The programs' ports first, in their order, the services' after, folded under a row of their own; pressed, shown
        // under it.)
        let ports = [port(445, false, 4, "", 1), port(3000, false, 9, "node.exe", 2), port(5353, true, 7, "", 0)];
        let said = |row: &Row| match row {
            Row::Port { port, protocol, name, connections, .. } => format!("{port} {protocol} {name} {connections}"),
            Row::Services { said, count, shown } => format!("{said} {count} {shown}"),
        };
        let folded: Vec<String> = rows(&ports, Lang::Zh).iter().map(said).collect();
        assert_eq!(folded, ["3000 TCP node 2 个连接", "5353 UDP 进程 7 ", "服务 1 个端口 false"]);
        assert_eq!(listed(&ports), 3);
        toggle_services();
        let shown: Vec<String> = rows(&ports, Lang::Zh).iter().map(said).collect();
        toggle_services();
        assert_eq!(shown, ["3000 TCP node 2 个连接", "5353 UDP 进程 7 ", "服务 1 个端口 true", "445 TCP System 1 个连接"]);
        let open: Vec<(String, bool)> = (0..10).map(|at| (format!("10.0.0.{at}:5000"), at % 2 == 0)).collect();
        let card = card_of(&port(3000, false, 9, "node.exe", 10), r"C:\node.exe".into(), &open, Lang::Zh);
        assert_eq!(card.facts[1], ("TCP 端口 3000".to_string(), "监听所有地址".to_string()));
        assert_eq!((card.connections.len(), card.more), (CONNECTIONS_TOLD, 2));
        assert_ne!(key_of(&port(3000, false, 9, "", 0)), key_of(&port(3000, true, 9, "", 0)));
    }
}
