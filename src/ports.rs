//! The ports programs listen on, for the ports component: every TCP socket listening and every UDP socket bound, of
//! IPv4 and IPv6, as Windows' IP Helper lists them with the process that owns each, one row for a program's port of a
//! protocol (its sockets on several addresses together), with how many connections it has open now. What owns a socket
//! is named from the processes already listed (see `metrics::ProcessTable`), and where a process's file is from what
//! Windows keeps of it (`SystemProcessIdInformation`): no process is opened (a game's anti-cheat takes a handle to its
//! process for an attack, see `presents`).

use std::net::{Ipv4Addr, Ipv6Addr};

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN,
    MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use crate::reading::{PortSample, Reach};

/// A socket as the tables list it: its protocol, its address and port, the address and port it is connected to (TCP's),
/// its state (TCP's), and its process.
#[derive(Clone, Debug, PartialEq)]
pub struct Socket {
    pub udp: bool,
    pub local: std::net::IpAddr,
    pub port: u16,
    pub remote: Option<(std::net::IpAddr, u16)>,
    pub state: Option<MIB_TCP_STATE>,
    pub pid: u32,
}

/// The first of the ports Windows gives out itself to a socket bound to none in particular (its dynamic range, IANA's,
/// RFC 6335). A UDP socket bound there is one a program sends from, its port chosen by no one and listened on by no one
/// who asks for it: not listed.
const DYNAMIC_FIRST: u16 = 49152;

/// A port as IP Helper writes it: in network order, in the low two bytes.
fn port_of(written: u32) -> u16 {
    u16::from_be(written as u16)
}

/// The rows of one of IP Helper's tables, read with `get` into a buffer as large as it asks for.
fn table<Row: Copy>(get: impl Fn(Option<*mut core::ffi::c_void>, &mut u32) -> u32) -> Vec<Row> {
    let mut size = 0u32;
    let mut buffer: Vec<u64> = Vec::new();
    // (Asked again where it grew between asking how large it is and reading it.)
    for _ in 0..4 {
        let result = get((!buffer.is_empty()).then(|| buffer.as_mut_ptr().cast()), &mut size);
        if result == NO_ERROR.0 && !buffer.is_empty() {
            // (A count of rows, then the rows, each aligned as the table's are: after four bytes, or eight.)
            let count = unsafe { *(buffer.as_ptr() as *const u32) } as usize;
            let first = std::mem::align_of::<Row>().max(4);
            let rows = unsafe { (buffer.as_ptr() as *const u8).add(first) as *const Row };
            return (0..count).map(|at| unsafe { *rows.add(at) }).collect();
        }
        if result != ERROR_INSUFFICIENT_BUFFER.0 && !(result == NO_ERROR.0 && buffer.is_empty()) {
            return Vec::new();
        }
        buffer = vec![0u64; (size as usize).div_ceil(8) + 1];
    }
    Vec::new()
}

/// Every TCP and UDP socket there is now, of IPv4 and IPv6.
pub fn sockets() -> Vec<Socket> {
    let mut sockets = Vec::new();
    let tcp4: Vec<MIB_TCPROW_OWNER_PID> = table(|buffer, size| unsafe { GetExtendedTcpTable(buffer, size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0) });
    sockets.extend(tcp4.iter().map(|row| Socket {
        udp: false,
        local: Ipv4Addr::from(u32::from_be(row.dwLocalAddr)).into(),
        port: port_of(row.dwLocalPort),
        remote: (row.dwState != MIB_TCP_STATE_LISTEN.0 as u32).then(|| (Ipv4Addr::from(u32::from_be(row.dwRemoteAddr)).into(), port_of(row.dwRemotePort))),
        state: Some(MIB_TCP_STATE(row.dwState as i32)),
        pid: row.dwOwningPid,
    }));
    let tcp6: Vec<MIB_TCP6ROW_OWNER_PID> = table(|buffer, size| unsafe { GetExtendedTcpTable(buffer, size, false, AF_INET6.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0) });
    sockets.extend(tcp6.iter().map(|row| Socket {
        udp: false,
        local: Ipv6Addr::from(row.ucLocalAddr).into(),
        port: port_of(row.dwLocalPort),
        remote: (row.dwState != MIB_TCP_STATE_LISTEN.0 as u32).then(|| (Ipv6Addr::from(row.ucRemoteAddr).into(), port_of(row.dwRemotePort))),
        state: Some(MIB_TCP_STATE(row.dwState as i32)),
        pid: row.dwOwningPid,
    }));
    let udp4: Vec<MIB_UDPROW_OWNER_PID> = table(|buffer, size| unsafe { GetExtendedUdpTable(buffer, size, false, AF_INET.0 as u32, UDP_TABLE_OWNER_PID, 0) });
    sockets.extend(udp4.iter().map(|row| Socket { udp: true, local: Ipv4Addr::from(u32::from_be(row.dwLocalAddr)).into(), port: port_of(row.dwLocalPort), remote: None, state: None, pid: row.dwOwningPid }));
    let udp6: Vec<MIB_UDP6ROW_OWNER_PID> = table(|buffer, size| unsafe { GetExtendedUdpTable(buffer, size, false, AF_INET6.0 as u32, UDP_TABLE_OWNER_PID, 0) });
    sockets.extend(udp6.iter().map(|row| Socket { udp: true, local: Ipv6Addr::from(row.ucLocalAddr).into(), port: port_of(row.dwLocalPort), remote: None, state: None, pid: row.dwOwningPid }));
    sockets
}

/// The ports listened on among `sockets`: a row for each program's port of a protocol, its sockets on several addresses
/// together, named by `name_of` (a process's executable's name, and whether it is a service's: of the services' session),
/// in order of port. A UDP port Windows gave out itself is not one (see `DYNAMIC_FIRST`).
pub fn listening(sockets: &[Socket], name_of: impl Fn(u32) -> Option<(String, bool)>) -> Vec<PortSample> {
    let mut ports: Vec<(PortSample, Vec<std::net::IpAddr>)> = Vec::new();
    for socket in sockets.iter().filter(|socket| if socket.udp { socket.port < DYNAMIC_FIRST } else { socket.state == Some(MIB_TCP_STATE_LISTEN) }) {
        match ports.iter_mut().find(|(port, _)| port.port == socket.port && port.udp == socket.udp && port.pid == socket.pid) {
            Some((_, addresses)) => addresses.push(socket.local),
            None => {
                let (name, service) = name_of(socket.pid).unwrap_or_default();
                ports.push((PortSample { port: socket.port, udp: socket.udp, pid: socket.pid, name, reach: Reach::Everywhere, connections: 0, service }, vec![socket.local]));
            }
        }
    }
    for (port, addresses) in &mut ports {
        port.reach = reach_of(addresses);
        if !port.udp {
            port.connections = sockets.iter().filter(|socket| !socket.udp && socket.port == port.port && socket.pid == port.pid && socket.state == Some(MIB_TCP_STATE_ESTAB)).count().min(u16::MAX as usize) as u16;
        }
    }
    let mut ports: Vec<PortSample> = ports.into_iter().map(|(port, _)| port).collect();
    ports.sort_by_key(|port| (port.port, port.udp, port.pid));
    ports
}

/// Where a port is reached from, listened on at `addresses`: anywhere where any is every address of its kind, this PC
/// alone where all are its loopback, else the first address listened on.
fn reach_of(addresses: &[std::net::IpAddr]) -> Reach {
    if addresses.iter().any(|address| address.is_unspecified()) {
        Reach::Everywhere
    } else if addresses.iter().all(|address| address.is_loopback()) {
        Reach::ThisPc
    } else {
        Reach::Address(addresses.first().map(ToString::to_string).unwrap_or_default())
    }
}

/// The connections open now to the TCP port `port` of process `pid`, each the address and port it is from: those
/// established first.
pub fn connections(port: u16, pid: u32) -> Vec<(String, bool)> {
    let mut found: Vec<(String, bool)> = sockets()
        .into_iter()
        .filter(|socket| !socket.udp && socket.port == port && socket.pid == pid && socket.state != Some(MIB_TCP_STATE_LISTEN))
        .filter_map(|socket| {
            let (address, port) = socket.remote?;
            let address = match address {
                std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(|| format!("[{v6}]"), |v4| v4.to_string()),
                v4 => v4.to_string(),
            };
            Some((format!("{address}:{port}"), socket.state == Some(MIB_TCP_STATE_ESTAB)))
        })
        .collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    found
}

/// Where the file process `pid` runs from is, as Windows keeps it (no handle to the process opened): none for one gone,
/// or the system's own (its idle process, the kernel).
pub fn path_of(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    let path = crate::audio::image_of(pid)?;
    // (Written as the kernel names it, from the volume's device: told by its drive's letter.)
    Some(crate::drives::dos_path(&path).unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket(udp: bool, local: &str, port: u16, state: Option<MIB_TCP_STATE>, pid: u32) -> Socket {
        Socket { udp, local: local.parse().unwrap(), port, remote: state.filter(|state| *state != MIB_TCP_STATE_LISTEN).map(|_| ("10.0.0.5".parse().unwrap(), 50000)), state, pid }
    }

    #[test]
    fn a_program_s_port_is_one_row() {
        let sockets = [
            socket(false, "0.0.0.0", 3000, Some(MIB_TCP_STATE_LISTEN), 9),
            socket(false, "::", 3000, Some(MIB_TCP_STATE_LISTEN), 9),
            socket(false, "10.0.0.2", 3000, Some(MIB_TCP_STATE_ESTAB), 9),
            socket(false, "10.0.0.2", 3000, Some(MIB_TCP_STATE_ESTAB), 9),
            socket(false, "10.0.0.2", 51000, Some(MIB_TCP_STATE_ESTAB), 9),
            socket(false, "127.0.0.1", 11434, Some(MIB_TCP_STATE_LISTEN), 7),
            socket(true, "0.0.0.0", 5353, None, 7),
            socket(false, "192.168.1.9", 80, Some(MIB_TCP_STATE_LISTEN), 7),
            // (A UDP port Windows gave out: none. A TCP one listened on there: one.)
            socket(true, "0.0.0.0", 61234, None, 9),
            socket(false, "0.0.0.0", 49670, Some(MIB_TCP_STATE_LISTEN), 4),
        ];
        let ports = listening(&sockets, |pid| Some((format!("p{pid}"), pid == 4)));
        let said: Vec<(u16, bool, &str, u16, bool)> = ports.iter().map(|port| (port.port, port.udp, port.name.as_str(), port.connections, port.service)).collect();
        assert_eq!(said, [(80, false, "p7", 0, false), (3000, false, "p9", 2, false), (5353, true, "p7", 0, false), (11434, false, "p7", 0, false), (49670, false, "p4", 0, true)]);
        assert_eq!(ports[0].reach, Reach::Address("192.168.1.9".into()));
        assert_eq!(ports[1].reach, Reach::Everywhere);
        assert_eq!(ports[3].reach, Reach::ThisPc);
    }

    #[test]
    #[ignore = "reads this PC's sockets"]
    fn this_pc_s_ports_are_read() {
        let ports = listening(&sockets(), |_| None);
        for port in &ports {
            println!("{} {} {} {:?} {:?} {}", port.port, if port.udp { "UDP" } else { "TCP" }, port.pid, path_of(port.pid), port.reach, port.connections);
        }
        assert!(ports.iter().any(|port| !port.udp), "{ports:?}");
        assert!(ports.iter().any(|port| port.pid == 4 || port.pid > 4));
    }

    #[test]
    fn a_program_s_file_is_told_by_its_drive_s_letter() {
        let own = path_of(std::process::id()).expect("this process's file");
        assert!(std::path::Path::new(&own).is_file(), "{own}");
        assert_eq!(path_of(4), None);
    }
}
