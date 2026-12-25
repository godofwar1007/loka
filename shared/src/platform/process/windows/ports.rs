use std::collections::BTreeSet;

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
    TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::{ADDRESS_FAMILY, AF_INET, AF_INET6};

const TABLE_TRIES: usize = 8;

fn listener_table(family: ADDRESS_FAMILY) -> std::io::Result<Vec<u32>> {
    let mut size = 16 * 1024u32;
    for _ in 0..TABLE_TRIES {
        let mut table = vec![0u32; (size as usize).div_ceil(4)];
        size = std::mem::size_of_val(table.as_slice()) as u32;
        let status = unsafe {
            GetExtendedTcpTable(table.as_mut_ptr().cast(), &mut size, 0, u32::from(family), TCP_TABLE_OWNER_PID_LISTENER, 0)
        };
        match status {
            NO_ERROR => return Ok(table),
            ERROR_INSUFFICIENT_BUFFER => size += 4 * 1024,
            error => return Err(std::io::Error::from_raw_os_error(error as i32)),
        }
    }
    Err(std::io::Error::from_raw_os_error(ERROR_INSUFFICIENT_BUFFER as i32))
}

fn table_rows<R: Copy>(table: &[u32], first_row: usize) -> Vec<R> {
    let count = table.first().map_or(0, |count| *count as usize);
    let room = std::mem::size_of_val(table).saturating_sub(first_row) / std::mem::size_of::<R>();
    let start = table.as_ptr().cast::<u8>();
    (0..count.min(room)).map(|row| unsafe { start.add(first_row + row * std::mem::size_of::<R>()).cast::<R>().read_unaligned() }).collect()
}

fn listeners(family: ADDRESS_FAMILY) -> std::io::Result<Vec<(u16, u32)>> {
    let table = listener_table(family)?;
    let port = |raw: u32| u16::from_be(raw as u16);
    Ok(if family == AF_INET6 {
        let rows: Vec<MIB_TCP6ROW_OWNER_PID> = table_rows(&table, std::mem::offset_of!(MIB_TCP6TABLE_OWNER_PID, table));
        rows.iter().map(|row| (port(row.dwLocalPort), row.dwOwningPid)).collect()
    } else {
        let rows: Vec<MIB_TCPROW_OWNER_PID> = table_rows(&table, std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table));
        rows.iter().map(|row| (port(row.dwLocalPort), row.dwOwningPid)).collect()
    })
}

pub fn port_listeners(port: u16) -> Vec<u32> {
    let mut found = BTreeSet::new();
    for family in [AF_INET, AF_INET6] {
        match listeners(family) {
            Ok(listeners) => found.extend(listeners.into_iter().filter(|(open, _)| *open == port).map(|(_, pid)| pid)),
            Err(error) => tracing::warn!(%error, port, "Could not read which programs listen on a port"),
        }
    }
    found.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::process::{Command, Stdio};

    const HELPER: &str = "platform::process::windows::ports::tests::a_helper_process_listens";
    const HELPER_ENV: &str = "LOKA_PORT_HELPER";

    #[test]
    #[ignore]
    fn a_helper_process_listens() {
        if let Ok(address) = std::env::var(HELPER_ENV) {
            let listener = TcpListener::bind(address).unwrap();
            println!("\nport={}", listener.local_addr().unwrap().port());
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    }

    #[test]
    fn a_port_belongs_to_the_program_that_listens_on_it() {
        for address in ["127.0.0.1:0", "[::1]:0", "0.0.0.0:0"] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", HELPER, "--ignored", "--nocapture"])
                .env(HELPER_ENV, address)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let output = BufReader::new(child.stdout.take().unwrap());
            let port = output.lines().map_while(Result::ok).find_map(|line| line.strip_prefix("port=")?.parse::<u16>().ok()).expect("a port");
            let found = port_listeners(port);
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(found, [child.id()], "{address}");
            assert!(port_listeners(port).is_empty(), "nothing listens after the program ended");
        }
    }

    #[test]
    fn a_connection_is_not_a_listener() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        assert_eq!(port_listeners(listener.local_addr().unwrap().port()), [std::process::id()]);
        assert!(port_listeners(client.local_addr().unwrap().port()).is_empty());
    }
}
