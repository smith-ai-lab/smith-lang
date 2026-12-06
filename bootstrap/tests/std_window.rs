//! `std.window`: the `<Window>` effect, `window.open` scoped frame lifecycle,
//! cross-platform native binary compilation (Linux, Windows, macOS), custom
//! `<Window>` handlers, and pure-Rust Wayland wire protocol framing/lifecycle.

use smith::target::Target;
use smith::target::window::wayland::{
    self, ObjectIds, WL_BUFFER_DESTROY, WL_COMPOSITOR_CREATE_SURFACE, WL_DISPLAY_GET_REGISTRY,
    WL_DISPLAY_ID, WL_DISPLAY_SYNC, WL_REGISTRY_BIND, WL_SHM_CREATE_POOL, WL_SHM_POOL_CREATE_BUFFER,
    WL_SHM_POOL_DESTROY, WL_SURFACE_ATTACH, WL_SURFACE_COMMIT, WL_SURFACE_DAMAGE_BUFFER,
    WL_SURFACE_DESTROY, WaylandEvent, WaylandMessage, WireWriter, XDG_SURFACE_ACK_CONFIGURE,
    XDG_SURFACE_DESTROY, XDG_SURFACE_GET_TOPLEVEL, XDG_TOPLEVEL_CLOSE_EVENT,
    XDG_TOPLEVEL_CONFIGURE_EVENT, XDG_TOPLEVEL_DESTROY, XDG_TOPLEVEL_SET_TITLE,
    XDG_WM_BASE_DESTROY, XDG_WM_BASE_GET_XDG_SURFACE, XDG_WM_BASE_PING_EVENT, XDG_WM_BASE_PONG,
};
use smith::{
    check, compile, emit_gpu_graphics_pipelines, emit_gpu_msl_graphics_pipelines, lower, scalar,
};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "spinning_triangle_compiles_to_native_binaries_on_all_os_targets",
        spinning_triangle_compiles_to_native_binaries_on_all_os_targets,
    ),
    (
        "window_effect_permission_handler_and_frame_linearity",
        window_effect_permission_handler_and_frame_linearity,
    ),
    (
        "wayland_wire_protocol_framing_and_socket_resolution",
        wayland_wire_protocol_framing_and_socket_resolution,
    ),
    (
        "wayland_connection_lifecycle_and_clean_teardown",
        wayland_connection_lifecycle_and_clean_teardown,
    ),
];

/// A 30-line spinning-triangle program using `std.gpu` and `std.window` with
/// zero external dependencies and zero user FFI.
const SPINNING_TRIANGLE_SOURCE: &str = r#"use std.gpu (Vec2, Vec4)
use std.gpu
use std.window (Window)
use std.window
struct Vertex {
  pos: Vec2
  color: Vec4
}
struct Uniforms { angle: f32 }
struct Inter { color: Vec4 }

fn main() <Window, Gpu, Diverge> {
  verts: [3]Vertex = [
    Vertex(pos: Vec2(x: 0.0, y: 0.5), color: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: -0.5, y: -0.5), color: Vec4(x: 0.0, y: 1.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: 0.5, y: -0.5), color: Vec4(x: 0.0, y: 0.0, z: 1.0, w: 1.0)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      x = v.pos.x * u.angle
      (Vec4(x: x, y: v.pos.y, z: 0.0, w: 1.0), Inter(color: v.color))
    },
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 { inter.color },
  )
  window.open("Triangle", 800, 600) { frame: mut gpu.Frame ->
    gpu.clear(mut frame, Vec4(x: 0.05, y: 0.05, z: 0.08, w: 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(angle: 1.0))
  }
}
"#;

fn spinning_triangle_compiles_to_native_binaries_on_all_os_targets() {
    assert!(
        SPINNING_TRIANGLE_SOURCE.lines().count() <= 30,
        "spinning triangle example should stay within 30 lines"
    );

    // Type-check and lower cleanly.
    check(SPINNING_TRIANGLE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let program = lower(SPINNING_TRIANGLE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));

    // Default `system_open` exits cleanly in the evaluator (no hang, zero leaks).
    let run = scalar::run(&program);
    assert_eq!(run.status, 0);

    // Graphics pipeline emits both SPIR-V 1.3 (Linux/Windows) and MSL (macOS).
    let spirv_pipes = emit_gpu_graphics_pipelines(SPINNING_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(spirv_pipes.len(), 1);
    let msl_pipes = emit_gpu_msl_graphics_pipelines(SPINNING_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(msl_pipes.len(), 1);

    // Compiles to standalone native binaries on all 6 OS targets with valid
    // executable headers (ELF on Linux, Mach-O on macOS, PE on Windows).
    let native_targets = [
        (Target::LinuxX64, b"\x7fELF".as_slice()),
        (Target::LinuxArm64, b"\x7fELF".as_slice()),
        (Target::MacosX64, b"\xcf\xfa\xed\xfe".as_slice()),
        (Target::MacosArm64, b"\xcf\xfa\xed\xfe".as_slice()),
        (Target::WindowsX64, b"MZ".as_slice()),
        (Target::WindowsArm64, b"MZ".as_slice()),
    ];
    for (target, magic) in native_targets {
        let bytes = compile(SPINNING_TRIANGLE_SOURCE.as_bytes(), target)
            .unwrap_or_else(|e| panic!("failed to compile for {}: {e:?}", target.name()));
        assert!(
            bytes.starts_with(magic),
            "target {} binary missing expected executable header",
            target.name()
        );
    }
}

fn window_effect_permission_handler_and_frame_linearity() {
    // 1. Calling `window.open` without `<Window>` is refused.
    let missing_effect = r#"use std.gpu (Vec4)
use std.gpu
use std.window

fn main() <Gpu, Diverge> {
  window.open("NoPerm", 320, 240) { frame: mut gpu.Frame ->
    gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
  }
}
"#;
    let errs = check(missing_effect.as_bytes()).expect_err("expected missing Window effect error");
    assert!(
        errs.iter().any(|e| e.message.contains("Window")),
        "expected error mentioning Window, got {errs:?}"
    );

    // 2. Custom `with Window` handler intercepts `window.open` without needing
    //    a live display server.
    let handled = r#"use std.console (Console, print)
use std.gpu (Frame, Vec4)
use std.gpu
use std.window (Window)
use std.window

fn mock_window[T](body: fn() -> T <Window, Gpu, Diverge>) -> T <Console, Alloc, Gpu, Diverge> {
  Window(
    open: fn(title, width, height, _body) {
      print("{title}:{width}x{height}")
    },
    body: body,
  )
}

fn main() <Console, Alloc, Gpu, Diverge> {
  with mock_window()
  window.open("Demo", 640, 480) { frame: mut Frame ->
    gpu.clear(mut frame, Vec4(x: 0.2, y: 0.4, z: 0.6, w: 1.0))
  }
}
"#;
    let program = lower(handled.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = String::from_utf8(scalar::run(&program).stdout).unwrap();
    assert_eq!(out, "Demo:640x480\n");

    // 3. `gpu.Frame` is `without Copy`: duplicating it inside `window.open` is refused.
    let dup_frame = r#"use std.gpu (Frame)
use std.window (Window)
use std.window

fn main() <Window, Gpu, Diverge> {
  window.open("Dup", 100, 100) { frame: mut Frame ->
    _ = (frame, frame)
  }
}
"#;
    let errs = check(dup_frame.as_bytes()).expect_err("expected Frame without Copy error");
    assert!(
        errs.iter().any(|e| e.message.contains("given away")),
        "expected use-after-move error mentioning `given away`, got {errs:?}"
    );
}

fn wayland_wire_protocol_framing_and_socket_resolution() {
    // Socket path resolution.
    assert_eq!(
        wayland::socket_path(Some("/run/user/1000"), Some("wayland-1"))
            .unwrap()
            .to_str()
            .unwrap(),
        "/run/user/1000/wayland-1"
    );
    assert_eq!(
        wayland::socket_path(Some("/run/user/1000"), None)
            .unwrap()
            .to_str()
            .unwrap(),
        "/run/user/1000/wayland-0"
    );
    assert_eq!(
        wayland::socket_path(None, Some("/tmp/custom-wl"))
            .unwrap()
            .to_str()
            .unwrap(),
        "/tmp/custom-wl"
    );
    assert!(wayland::socket_path(None, None).is_err());

    // String alignment and round-trip framing for titles of various lengths.
    for title in ["", "A", "AB", "ABC", "ABCD", "Triangle", "Smith Window 3D"] {
        let msg = wayland::xdg_toplevel_set_title(8, title);
        let bytes = msg.encode().unwrap();
        assert_eq!(bytes.len() % 4, 0, "wire message must be 4-byte aligned");

        // Partial buffers return Ok(None).
        assert_eq!(WaylandMessage::decode(&bytes[..4]).unwrap(), None);
        assert_eq!(
            WaylandMessage::decode(&bytes[..bytes.len() - 1]).unwrap(),
            None
        );

        let (decoded, consumed) = WaylandMessage::decode(&bytes).unwrap().unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(decoded, msg);
    }

    // Reject invalid header length (< 8 or unaligned).
    let mut bad = Vec::new();
    bad.extend_from_slice(&1u32.to_ne_bytes());
    bad.extend_from_slice(&(6u32 << 16).to_ne_bytes());
    assert!(WaylandMessage::decode(&bad).is_err());

    // Decode server events.
    let ids = ObjectIds {
        registry: 2,
        sync_callback: 3,
        xdg_wm_base: 5,
        xdg_surface: 7,
        xdg_toplevel: 8,
    };
    let mut gw = WireWriter::new();
    gw.put_u32(11);
    gw.put_str("wl_compositor");
    gw.put_u32(4);
    let global_msg = WaylandMessage {
        object_id: 2,
        opcode: wayland::WL_REGISTRY_GLOBAL_EVENT,
        payload: gw.finish(),
    };
    assert_eq!(
        wayland::decode_event(&global_msg, ids).unwrap(),
        WaylandEvent::RegistryGlobal {
            name: 11,
            interface: "wl_compositor".to_string(),
            version: 4,
        }
    );
}

#[cfg(unix)]
fn wayland_connection_lifecycle_and_clean_teardown() {
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixStream;

    use wayland::WaylandConnection;

    let (client, mut server) = UnixStream::pair().expect("UnixStream::pair");
    server.set_nonblocking(true).unwrap();

    // Helper to write a framed server event into the mock compositor socket.
    let send_ev = |srv: &mut UnixStream, object_id: u32, opcode: u16, payload: Vec<u8>| {
        let bytes = WaylandMessage {
            object_id,
            opcode,
            payload,
        }
        .encode()
        .unwrap();
        srv.write_all(&bytes).unwrap();
    };

    // Pre-queue compositor handshake responses (globals + sync callback done +
    // initial xdg_surface.configure) so `from_stream` runs deterministically on
    // the same thread with no sleep.
    let mut g1 = WireWriter::new();
    g1.put_u32(1);
    g1.put_str("wl_compositor");
    g1.put_u32(4);
    send_ev(&mut server, 2, wayland::WL_REGISTRY_GLOBAL_EVENT, g1.finish());

    let mut g2 = WireWriter::new();
    g2.put_u32(2);
    g2.put_str("xdg_wm_base");
    g2.put_u32(2);
    send_ev(&mut server, 2, wayland::WL_REGISTRY_GLOBAL_EVENT, g2.finish());

    let mut g3 = WireWriter::new();
    g3.put_u32(3);
    g3.put_str("wl_shm");
    g3.put_u32(1);
    send_ev(&mut server, 2, wayland::WL_REGISTRY_GLOBAL_EVENT, g3.finish());

    let mut done = WireWriter::new();
    done.put_u32(1);
    send_ev(&mut server, 3, wayland::WL_CALLBACK_DONE_EVENT, done.finish());

    let mut init_cfg = WireWriter::new();
    init_cfg.put_u32(1);
    send_ev(
        &mut server,
        7,
        wayland::XDG_SURFACE_CONFIGURE_EVENT,
        init_cfg.finish(),
    );

    let mut conn = WaylandConnection::from_stream(client, "Triangle", 800, 600).unwrap();
    assert!(conn.configured());
    assert_eq!(conn.width(), 800);
    assert_eq!(conn.height(), 600);
    assert!(!conn.is_closed());

    // Drain all client requests sent during initialization.
    let drain_client_msgs = |srv: &mut UnixStream| -> Vec<WaylandMessage> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            match srv.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("mock compositor read failed: {e}"),
            }
        }
        let mut msgs = Vec::new();
        let mut off = 0;
        while let Some((m, n)) = WaylandMessage::decode(&buf[off..]).unwrap() {
            msgs.push(m);
            off += n;
        }
        assert_eq!(off, buf.len());
        msgs
    };

    let init_msgs = drain_client_msgs(&mut server);
    let opcodes: Vec<(u32, u16)> = init_msgs.iter().map(|m| (m.object_id, m.opcode)).collect();
    assert_eq!(
        opcodes,
        vec![
            (WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY),
            (WL_DISPLAY_ID, WL_DISPLAY_SYNC),
            (2, WL_REGISTRY_BIND),
            (2, WL_REGISTRY_BIND),
            (2, WL_REGISTRY_BIND),
            (4, WL_COMPOSITOR_CREATE_SURFACE),
            (5, XDG_WM_BASE_GET_XDG_SURFACE),
            (7, XDG_SURFACE_GET_TOPLEVEL),
            (8, XDG_TOPLEVEL_SET_TITLE),
            (6, WL_SURFACE_COMMIT),
            (7, XDG_SURFACE_ACK_CONFIGURE),
            (6, WL_SURFACE_COMMIT),
        ]
    );

    // Present a 2x2 RGBA frame via wl_shm and verify the exact wire sequence.
    let rgba = [
        255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    conn.present_rgba(2, 2, &rgba).unwrap();
    let present_msgs = drain_client_msgs(&mut server);
    let present_ops: Vec<(u32, u16)> = present_msgs.iter().map(|m| (m.object_id, m.opcode)).collect();
    assert_eq!(
        present_ops,
        vec![
            (9, WL_SHM_CREATE_POOL),
            (10, WL_SHM_POOL_CREATE_BUFFER),
            (6, WL_SURFACE_ATTACH),
            (6, WL_SURFACE_DAMAGE_BUFFER),
            (6, WL_SURFACE_COMMIT),
        ]
    );

    // Presenting a second frame of the same dimensions reuses the shm pool/buffer.
    conn.present_rgba(2, 2, &rgba).unwrap();
    let present2_msgs = drain_client_msgs(&mut server);
    let present2_ops: Vec<(u32, u16)> = present2_msgs
        .iter()
        .map(|m| (m.object_id, m.opcode))
        .collect();
    assert_eq!(
        present2_ops,
        vec![
            (6, WL_SURFACE_ATTACH),
            (6, WL_SURFACE_DAMAGE_BUFFER),
            (6, WL_SURFACE_COMMIT),
        ]
    );

    // Compositor sends ping, toplevel resize configure, and surface configure.
    let mut ping = WireWriter::new();
    ping.put_u32(99);
    send_ev(&mut server, 5, XDG_WM_BASE_PING_EVENT, ping.finish());

    let mut tl_cfg = WireWriter::new();
    tl_cfg.put_i32(1024);
    tl_cfg.put_i32(768);
    tl_cfg.put_array(&[]);
    send_ev(&mut server, 8, XDG_TOPLEVEL_CONFIGURE_EVENT, tl_cfg.finish());

    let mut sf_cfg = WireWriter::new();
    sf_cfg.put_u32(42);
    send_ev(
        &mut server,
        7,
        wayland::XDG_SURFACE_CONFIGURE_EVENT,
        sf_cfg.finish(),
    );

    assert!(conn.pump_events().unwrap());
    assert!(conn.configured());
    assert_eq!(conn.width(), 1024);
    assert_eq!(conn.height(), 768);

    let reply_msgs = drain_client_msgs(&mut server);
    let reply_ops: Vec<(u32, u16)> = reply_msgs.iter().map(|m| (m.object_id, m.opcode)).collect();
    assert_eq!(
        reply_ops,
        vec![
            (5, XDG_WM_BASE_PONG),
            (7, XDG_SURFACE_ACK_CONFIGURE),
            (6, WL_SURFACE_COMMIT),
        ]
    );

    // Compositor sends xdg_toplevel.close -> pump_events returns Ok(false).
    send_ev(&mut server, 8, XDG_TOPLEVEL_CLOSE_EVENT, Vec::new());
    assert!(!conn.pump_events().unwrap());
    assert!(conn.is_closed());

    // Dropping the connection destroys Wayland objects in reverse creation order.
    drop(conn);
    let teardown_msgs = drain_client_msgs(&mut server);
    let teardown_ops: Vec<(u32, u16)> = teardown_msgs
        .iter()
        .map(|m| (m.object_id, m.opcode))
        .collect();
    assert_eq!(
        teardown_ops,
        vec![
            (11, WL_BUFFER_DESTROY),
            (10, WL_SHM_POOL_DESTROY),
            (8, XDG_TOPLEVEL_DESTROY),
            (7, XDG_SURFACE_DESTROY),
            (6, WL_SURFACE_DESTROY),
            (5, XDG_WM_BASE_DESTROY),
        ]
    );
}

#[cfg(not(unix))]
fn wayland_connection_lifecycle_and_clean_teardown() {
    // Unix domain socketpair test runs on Linux and macOS; wire framing is
    // already verified above on Windows.
}
