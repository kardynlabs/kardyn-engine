use std::{
    fs,
    net::{SocketAddr, TcpListener, UdpSocket},
    process::Command,
    time::{Duration, Instant},
};

const LOCAL: &str = "127.0.0.1:0";

fn host() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kardyn"));
    command.env("KARDYN_TELEMETRY", "0").arg("host");
    command
}

fn fails(command: &mut Command, expected: &str) {
    let output = command.output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(expected),
        "{output:?}"
    );
}

#[test]
fn rejects_missing_ws_invalid_capacities_and_protocol_mismatches() {
    fails(host().args(["--ticks", "0"]), "--ws");
    for players in ["1", "9"] {
        fails(
            host().args(["--ws", LOCAL, "--players", players, "--ticks", "0"]),
            "--players",
        );
    }
    fails(
        host().args(["--ws", LOCAL, "--protocol-id", "42", "--ticks", "0"]),
        "fixed script session protocol",
    );
}

#[test]
fn validates_project_dependencies_before_binding_and_reports_address_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("scene.toml");
    let udp = UdpSocket::bind(LOCAL).unwrap();
    let occupied = udp.local_addr().unwrap().to_string();
    let mut command = host();
    command
        .current_dir(dir.path())
        .args([".", "--ws", LOCAL, "--udp", &occupied, "--ticks", "0"]);
    fails(&mut command, "scene file not found");
    let scene = "[scene]\nname='host'\nmode='2d'\n";
    fs::write(&entry, format!("{scene}[[scripts]]\npath='absent.ts'\n")).unwrap();
    fails(&mut command, "absent.ts");
    fs::write(&entry, scene).unwrap();
    fails(&mut command, "binding UDP");
    let tcp = TcpListener::bind(LOCAL).unwrap();
    fails(
        host().arg(&entry).args([
            "--ws",
            &tcp.local_addr().unwrap().to_string(),
            "--ticks",
            "0",
        ]),
        "binding WebSocket",
    );
    for scene in [dir.path(), &entry] {
        let output = host()
            .arg(scene)
            .args(["--ws", LOCAL, "--ticks", "0"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn reports_bound_addresses_and_exits_after_requested_ticks() {
    let start = Instant::now();
    let output = host()
        .args([
            "--ws",
            LOCAL,
            "--udp",
            LOCAL,
            "--ticks",
            "4",
            "--protocol-id",
            "0x4B444E01",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(start.elapsed() >= Duration::from_millis(50));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut lines = stdout.lines();
    for transport in ["UDP", "WebSocket"] {
        let address: SocketAddr = lines
            .next()
            .unwrap()
            .strip_prefix(&format!("Kardyn host {transport} listening on "))
            .unwrap()
            .parse()
            .unwrap();
        assert!(address.ip().is_loopback());
        assert_ne!(address.port(), 0);
    }
    assert_eq!(lines.next(), None);
}

#[test]
fn supports_every_script_session_capacity() {
    for players in 2..=8 {
        let output = host()
            .args([
                "--ws",
                LOCAL,
                "--players",
                &players.to_string(),
                "--ticks",
                "1",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}
