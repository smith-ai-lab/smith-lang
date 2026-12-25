//! `std.window`: the `<Window>` effect, pull-based `window.open` / `next_event`
//! / `request_redraw` / `render` lifecycle, cross-platform native binary
//! compilation (Linux, Windows, macOS), custom `<Window>` handlers with
//! scripted event sequences, and pure-Rust Wayland wire protocol framing,
//! `wl_seat`/`wl_keyboard`/`wl_pointer` input decoding, and lifecycle.

use smith::target::Target;
use smith::target::window::wayland::{
    self, EVDEV_KEY_ENTER, EVDEV_KEY_ESC, EVDEV_KEY_SPACE, LINUX_BTN_LEFT, LINUX_BTN_RIGHT,
    ObjectIds, WL_BUFFER_DESTROY, WL_COMPOSITOR_CREATE_SURFACE, WL_DISPLAY_GET_REGISTRY,
    WL_DISPLAY_ID, WL_DISPLAY_SYNC, WL_KEYBOARD_KEY_EVENT, WL_KEYBOARD_KEY_STATE_PRESSED,
    WL_KEYBOARD_KEY_STATE_RELEASED, WL_KEYBOARD_RELEASE, WL_POINTER_BUTTON_EVENT,
    WL_POINTER_BUTTON_STATE_PRESSED, WL_POINTER_BUTTON_STATE_RELEASED, WL_POINTER_MOTION_EVENT,
    WL_POINTER_RELEASE, WL_REGISTRY_BIND, WL_SEAT_CAPABILITIES_EVENT, WL_SEAT_CAPABILITY_KEYBOARD,
    WL_SEAT_CAPABILITY_POINTER, WL_SEAT_GET_KEYBOARD, WL_SEAT_GET_POINTER, WL_SEAT_RELEASE,
    WL_SHM_CREATE_POOL, WL_SHM_POOL_CREATE_BUFFER, WL_SHM_POOL_DESTROY, WL_SURFACE_ATTACH,
    WL_SURFACE_COMMIT, WL_SURFACE_DAMAGE_BUFFER, WL_SURFACE_DESTROY, WaylandEvent, WaylandMessage,
    WireWriter, XDG_SURFACE_ACK_CONFIGURE, XDG_SURFACE_DESTROY, XDG_SURFACE_GET_TOPLEVEL,
    XDG_TOPLEVEL_CLOSE_EVENT, XDG_TOPLEVEL_CONFIGURE_EVENT, XDG_TOPLEVEL_DESTROY,
    XDG_TOPLEVEL_SET_TITLE, XDG_WM_BASE_DESTROY, XDG_WM_BASE_GET_XDG_SURFACE,
    XDG_WM_BASE_PING_EVENT, XDG_WM_BASE_PONG,
};
use smith::target::window::{PointerButton, WindowConfig, WindowEvent, WindowKey};
use smith::target::window_runtime::{
    GRAPHICS_SHADER_MSL, GRAPHICS_SHADER_SPIRV, HostDraw, MAX_ENTRY_BYTES, MAX_MESH_BYTES,
    MAX_SHADER_BYTES, MAX_TITLE_BYTES, MAX_UNIFORM_BYTES, MAX_VERTEX_FIELDS, OP_WIN_CREATE,
    OP_WIN_DRAW, OP_WIN_REGISTER_PIPELINE, OP_WIN_UPLOAD_MESH, StoredPipeline, WINDOW_FD,
    WindowBackend, decode_window_event, encode_window_event, serve_stream_with_backend,
};
use smith::{
    check, compile, emit_gpu_graphics_pipelines, emit_gpu_msl_graphics_pipelines, lower, scalar,
};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "pull_triangle_compiles_to_native_binaries_on_all_os_targets",
        pull_triangle_compiles_to_native_binaries_on_all_os_targets,
    ),
    (
        "window_pull_events_custom_handler_and_linearity",
        window_pull_events_custom_handler_and_linearity,
    ),
    (
        "wayland_wire_protocol_framing_and_input_decoding",
        wayland_wire_protocol_framing_and_input_decoding,
    ),
    (
        "wayland_pull_event_queue_and_clean_teardown",
        wayland_pull_event_queue_and_clean_teardown,
    ),
    (
        "window_runtime_event_codec_and_uses_window",
        window_runtime_event_codec_and_uses_window,
    ),
    (
        "window_runtime_caps_wire_allocations_and_handles_truncation",
        window_runtime_caps_wire_allocations_and_handles_truncation,
    ),
];

pub const MACHINE: &[Test] = &[(
    "native_window_runtime_ipc_roundtrip_and_headless_fallback",
    native_window_runtime_ipc_roundtrip_and_headless_fallback,
)];

/// A pull-based triangle program using `std.gpu` and `std.window` that renders
/// on `.redraw` and closes cleanly on `.close` or `.key_down(.escape)`.
const PULL_TRIANGLE_SOURCE: &str = r#"use std.gpu (Vec2, Vec4)
use std.gpu
use std.window (Win, Window)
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
  window.open("Triangle", 800, 600) { win: mut Win ->
    loop {
      ev = window.next_event(mut win)
      match ev {
        .close { break }
        .key_down(.escape) { break }
        .redraw {
          window.render(mut win) { frame: mut gpu.Frame ->
            gpu.clear(mut frame, Vec4(x: 0.05, y: 0.05, z: 0.08, w: 1.0))
            gpu.draw(mut frame, pipe, tri, Uniforms(angle: 1.0))
          }
        }
        _ {}
      }
    }
  }
}
"#;

fn pull_triangle_compiles_to_native_binaries_on_all_os_targets() {
    // Type-check and lower cleanly.
    check(PULL_TRIANGLE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let program = lower(PULL_TRIANGLE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));

    // Default `system_*` stubs return `.close` from `next_event`, so the loop
    // exits cleanly in the evaluator (no hang, zero leaks).
    let run = scalar::run(&program);
    assert_eq!(run.status, 0);

    // Graphics pipeline emits both SPIR-V 1.3 (Linux/Windows) and MSL (macOS).
    let spirv_pipes = emit_gpu_graphics_pipelines(PULL_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(spirv_pipes.len(), 1);
    let msl_pipes = emit_gpu_msl_graphics_pipelines(PULL_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(msl_pipes.len(), 1);

    // Compiles to standalone executables for every target in `Target::ALL`
    // with valid binary headers (ELF, Mach-O, PE, or WebAssembly).
    let valid_headers: &[&[u8]] = &[b"\x7fELF", b"\xcf\xfa\xed\xfe", b"MZ", b"\0asm"];
    for &target in Target::ALL {
        let bytes = compile(PULL_TRIANGLE_SOURCE.as_bytes(), target)
            .unwrap_or_else(|e| panic!("failed to compile for {}: {e:?}", target.name()));
        assert!(
            valid_headers.iter().any(|magic| bytes.starts_with(magic)),
            "target {} binary missing expected executable header",
            target.name()
        );
    }
}

fn window_pull_events_custom_handler_and_linearity() {
    // 1. Calling `window.open` without `<Window>` is refused.
    let missing_effect = r#"use std.window (Win)
use std.window

fn main() <Gpu, Diverge> {
  window.open("NoPerm", 320, 240) { win: mut Win ->
    _ = window.next_event(mut win)
  }
}
"#;
    let errs = check(missing_effect.as_bytes()).expect_err("expected missing Window effect error");
    assert!(
        errs.iter().any(|e| e.message.contains("Window")),
        "expected error mentioning Window, got {errs:?}"
    );

    // 2. Custom `with Window` handler drives a scripted `Event` sequence
    //    (resize, pointer move, pointer button, redraw -> render +
    //    request_redraw, redraw, key_down(.escape) -> exit) with no display
    //    server.
    let handled = r#"use std.console (Console, print)
use std.gpu (Frame, Vec4)
use std.gpu
use std.int (wrapping_add)
use std.window (Button, Event, Key, Point, PointerButton, Size, Win, Window)
use std.window

fn scripted_window[T](body: fn() -> T <Window, Gpu, Diverge>) -> T <Console, Alloc, Gpu, Diverge> {
  mut step: u64 = 0
  mut redraw_pending = false
  Window(
    create: fn(title, width, height) {
      print("open:{title}:{width}x{height}")
      window.handle(1)
    },
    close: fn(_win) {
      print("closed")
    },
    next_event: fn(_win: mut Win) -> Event {
      if redraw_pending {
        redraw_pending = false
        Event.redraw
      } else {
        s = step
        step = wrapping_add(s, 1)
        match s {
          0 { Event.resize(Size(width: 1024, height: 768)) }
          1 { Event.pointer_move(Point(x: 12.5, y: 24.0)) }
          2 { Event.pointer_button(PointerButton(button: .left, pressed: true)) }
          3 { Event.redraw }
          4 { Event.key_down(.space) }
          5 { Event.key_up(.space) }
          6 { Event.key_down(.char('1')) }
          7 { Event.key_down(.char('m')) }
          _ { Event.key_down(.escape) }
        }
      }
    },
    request_redraw: fn(_win: mut Win) {
      redraw_pending = true
    },
    render: fn(_win: mut Win, _draw) {
      print("render")
    },
    body: body,
  )
}

fn main() <Console, Alloc, Gpu, Diverge> {
  with scripted_window()
  mut frames: u64 = 0
  window.open("Demo", 640, 480) { win: mut Win ->
    loop {
      ev = window.next_event(mut win)
      match ev {
        .close { break }
        .resize(sz) { print("resize:{sz.width}x{sz.height}") }
        .pointer_move(_pt) { print("move") }
        .pointer_button(pb) {
          if pb.pressed { print("down") } else { print("up") }
        }
        .redraw {
          window.render(mut win) { frame: mut Frame ->
            gpu.clear(mut frame, Vec4(x: 0.2, y: 0.4, z: 0.6, w: 1.0))
          }
          frames = wrapping_add(frames, 1)
          if frames == 1 {
            window.request_redraw(mut win)
          }
        }
        .key_down(.space) { print("space_down") }
        .key_up(.space) { print("space_up") }
        .key_down(.char('1')) { print("char_1") }
        .key_down(.char('m')) { print("char_m") }
        .key_down(.escape) {
          print("escape")
          break
        }
        _ {}
      }
    }
  }
}
"#;
    let program = lower(handled.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let out = String::from_utf8(scalar::run(&program).stdout).unwrap();
    assert_eq!(
        out,
        "open:Demo:640x480\nresize:1024x768\nmove\ndown\nrender\nrender\nspace_down\nspace_up\nchar_1\nchar_m\nescape\nclosed\n"
    );

    // 3. `Win` is `without Copy`: duplicating it inside `window.open` is refused.
    let dup_win = r#"use std.window (Win, Window)
use std.window

fn main() <Window, Gpu, Diverge> {
  window.open("DupWin", 100, 100) { win: mut Win ->
    _ = (win, win)
  }
}
"#;
    let errs = check(dup_win.as_bytes()).expect_err("expected Win without Copy error");
    assert!(
        errs.iter().any(|e| e.message.contains("given away")),
        "expected use-after-move error mentioning `given away`, got {errs:?}"
    );

    // 4. `Win` fields are private: user code cannot forge a `Win` directly.
    let forge_win = r#"use std.window (Win)

fn main() {
  _ = Win(id: 1, opened: true)
}
"#;
    assert!(
        check(forge_win.as_bytes()).is_err(),
        "forging Win directly with private fields must be refused"
    );

    // 5. `gpu.Frame` is `without Copy`: duplicating it inside `window.render` is refused.
    let dup_frame = r#"use std.gpu (Frame)
use std.window (Win, Window)
use std.window

fn main() <Window, Gpu, Diverge> {
  window.open("DupFrame", 100, 100) { win: mut Win ->
    window.render(mut win) { frame: mut Frame ->
      _ = (frame, frame)
    }
  }
}
"#;
    let errs = check(dup_frame.as_bytes()).expect_err("expected Frame without Copy error");
    assert!(
        errs.iter().any(|e| e.message.contains("given away")),
        "expected use-after-move error mentioning `given away`, got {errs:?}"
    );
}

fn wayland_wire_protocol_framing_and_input_decoding() {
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

    // Decode server events including wl_seat, wl_pointer, and wl_keyboard.
    let ids = ObjectIds {
        registry: 2,
        sync_callback: 3,
        xdg_wm_base: 5,
        xdg_surface: 7,
        xdg_toplevel: 8,
        wl_seat: 10,
        wl_pointer: 11,
        wl_keyboard: 12,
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

    // wl_seat.capabilities
    let mut cap = WireWriter::new();
    cap.put_u32(WL_SEAT_CAPABILITY_POINTER | WL_SEAT_CAPABILITY_KEYBOARD);
    assert_eq!(
        wayland::decode_event(
            &WaylandMessage {
                object_id: 10,
                opcode: WL_SEAT_CAPABILITIES_EVENT,
                payload: cap.finish(),
            },
            ids,
        )
        .unwrap(),
        WaylandEvent::WlSeatCapabilities {
            capabilities: WL_SEAT_CAPABILITY_POINTER | WL_SEAT_CAPABILITY_KEYBOARD,
        }
    );

    // wl_pointer.motion (24.8 fixed-point coordinates)
    let mut mot = WireWriter::new();
    mot.put_u32(100);
    mot.put_i32(128 * 256 + 128); // 128.5
    mot.put_i32(64 * 256); // 64.0
    assert_eq!(
        wayland::decode_event(
            &WaylandMessage {
                object_id: 11,
                opcode: WL_POINTER_MOTION_EVENT,
                payload: mot.finish(),
            },
            ids,
        )
        .unwrap(),
        WaylandEvent::WlPointerMotion {
            time: 100,
            surface_x: 128 * 256 + 128,
            surface_y: 64 * 256,
        }
    );
    assert_eq!(wayland::fixed_to_f32(128 * 256 + 128), 128.5);

    // wl_pointer.button
    let mut btn = WireWriter::new();
    btn.put_u32(1);
    btn.put_u32(101);
    btn.put_u32(LINUX_BTN_LEFT);
    btn.put_u32(WL_POINTER_BUTTON_STATE_PRESSED);
    assert_eq!(
        wayland::decode_event(
            &WaylandMessage {
                object_id: 11,
                opcode: WL_POINTER_BUTTON_EVENT,
                payload: btn.finish(),
            },
            ids,
        )
        .unwrap(),
        WaylandEvent::WlPointerButton {
            serial: 1,
            time: 101,
            button: LINUX_BTN_LEFT,
            state: WL_POINTER_BUTTON_STATE_PRESSED,
        }
    );

    // wl_keyboard.key
    let mut key = WireWriter::new();
    key.put_u32(2);
    key.put_u32(102);
    key.put_u32(EVDEV_KEY_ESC);
    key.put_u32(WL_KEYBOARD_KEY_STATE_PRESSED);
    assert_eq!(
        wayland::decode_event(
            &WaylandMessage {
                object_id: 12,
                opcode: WL_KEYBOARD_KEY_EVENT,
                payload: key.finish(),
            },
            ids,
        )
        .unwrap(),
        WaylandEvent::WlKeyboardKey {
            serial: 2,
            time: 102,
            key: EVDEV_KEY_ESC,
            state: WL_KEYBOARD_KEY_STATE_PRESSED,
        }
    );

    // Evdev key and button mapping helpers.
    assert_eq!(wayland::evdev_to_key(EVDEV_KEY_ESC), WindowKey::Escape);
    assert_eq!(wayland::evdev_to_key(EVDEV_KEY_ENTER), WindowKey::Enter);
    assert_eq!(wayland::evdev_to_key(EVDEV_KEY_SPACE), WindowKey::Space);
    assert_eq!(wayland::evdev_to_key(42), WindowKey::Code(42));
    assert_eq!(
        wayland::linux_button_to_pointer_button(LINUX_BTN_LEFT),
        PointerButton::Left
    );
    assert_eq!(
        wayland::linux_button_to_pointer_button(LINUX_BTN_RIGHT),
        PointerButton::Right
    );
    assert_eq!(
        wayland::linux_button_to_pointer_button(0x115),
        PointerButton::Other(0x115)
    );
}

#[cfg(unix)]
fn wayland_pull_event_queue_and_clean_teardown() {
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

    // Pre-queue compositor handshake responses (globals including wl_seat +
    // sync callback done + initial xdg_surface.configure).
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

    let mut g4 = WireWriter::new();
    g4.put_u32(4);
    g4.put_str("wl_seat");
    g4.put_u32(5);
    send_ev(&mut server, 2, wayland::WL_REGISTRY_GLOBAL_EVENT, g4.finish());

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
    assert_eq!(conn.seat_id(), 10);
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

    // Initial configure schedules a Redraw event.
    assert_eq!(conn.next_event().unwrap(), WindowEvent::Redraw);

    // Compositor advertises pointer + keyboard capabilities on wl_seat (id 10).
    let mut caps = WireWriter::new();
    caps.put_u32(WL_SEAT_CAPABILITY_POINTER | WL_SEAT_CAPABILITY_KEYBOARD);
    send_ev(&mut server, 10, WL_SEAT_CAPABILITIES_EVENT, caps.finish());

    // Queue a manual request_redraw so next_event drains the socket and binds
    // wl_pointer (11) and wl_keyboard (12) without blocking.
    conn.request_redraw();
    assert_eq!(conn.next_event().unwrap(), WindowEvent::Redraw);
    assert_eq!(conn.pointer_id(), 11);
    assert_eq!(conn.keyboard_id(), 12);

    let seat_msgs = drain_client_msgs(&mut server);
    let seat_ops: Vec<(u32, u16)> = seat_msgs.iter().map(|m| (m.object_id, m.opcode)).collect();
    assert_eq!(
        seat_ops,
        vec![(10, WL_SEAT_GET_POINTER), (10, WL_SEAT_GET_KEYBOARD)]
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
            (13, WL_SHM_POOL_CREATE_BUFFER),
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

    // Compositor sends ping, resize configure, pointer move, pointer button
    // press/release, key down/up, and close — verify exact FIFO ordering!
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

    let mut motion = WireWriter::new();
    motion.put_u32(10);
    motion.put_i32(50 * 256);
    motion.put_i32(75 * 256 + 128);
    send_ev(&mut server, 11, WL_POINTER_MOTION_EVENT, motion.finish());

    let mut btn_down = WireWriter::new();
    btn_down.put_u32(1);
    btn_down.put_u32(11);
    btn_down.put_u32(LINUX_BTN_LEFT);
    btn_down.put_u32(WL_POINTER_BUTTON_STATE_PRESSED);
    send_ev(&mut server, 11, WL_POINTER_BUTTON_EVENT, btn_down.finish());

    let mut btn_up = WireWriter::new();
    btn_up.put_u32(2);
    btn_up.put_u32(12);
    btn_up.put_u32(LINUX_BTN_LEFT);
    btn_up.put_u32(WL_POINTER_BUTTON_STATE_RELEASED);
    send_ev(&mut server, 11, WL_POINTER_BUTTON_EVENT, btn_up.finish());

    let mut key_down = WireWriter::new();
    key_down.put_u32(3);
    key_down.put_u32(13);
    key_down.put_u32(EVDEV_KEY_ESC);
    key_down.put_u32(WL_KEYBOARD_KEY_STATE_PRESSED);
    send_ev(&mut server, 12, WL_KEYBOARD_KEY_EVENT, key_down.finish());

    let mut key_up = WireWriter::new();
    key_up.put_u32(4);
    key_up.put_u32(14);
    key_up.put_u32(EVDEV_KEY_ESC);
    key_up.put_u32(WL_KEYBOARD_KEY_STATE_RELEASED);
    send_ev(&mut server, 12, WL_KEYBOARD_KEY_EVENT, key_up.finish());

    send_ev(&mut server, 8, XDG_TOPLEVEL_CLOSE_EVENT, Vec::new());

    // Pull events one by one in exact FIFO order (queued OS events before
    // deferred Redraw from resize).
    assert_eq!(
        conn.next_event().unwrap(),
        WindowEvent::Resize {
            width: 1024,
            height: 768,
        }
    );
    assert_eq!(conn.width(), 1024);
    assert_eq!(conn.height(), 768);

    // Ping + configure ack/commit replies were sent on the first drain.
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

    assert_eq!(
        conn.next_event().unwrap(),
        WindowEvent::PointerMove { x: 50.0, y: 75.5 }
    );
    assert_eq!(
        conn.next_event().unwrap(),
        WindowEvent::PointerButton {
            button: PointerButton::Left,
            pressed: true,
        }
    );
    assert_eq!(
        conn.next_event().unwrap(),
        WindowEvent::PointerButton {
            button: PointerButton::Left,
            pressed: false,
        }
    );
    assert_eq!(
        conn.next_event().unwrap(),
        WindowEvent::KeyDown(WindowKey::Escape)
    );
    assert_eq!(
        conn.next_event().unwrap(),
        WindowEvent::KeyUp(WindowKey::Escape)
    );
    assert_eq!(conn.next_event().unwrap(), WindowEvent::Close);
    assert!(conn.is_closed());

    // Resize also scheduled a Redraw, which drains cleanly; subsequent calls
    // return Close without blocking.
    assert_eq!(conn.next_event().unwrap(), WindowEvent::Redraw);
    assert_eq!(conn.next_event().unwrap(), WindowEvent::Close);

    // Dropping the connection releases Wayland objects in reverse creation order.
    drop(conn);
    let teardown_msgs = drain_client_msgs(&mut server);
    let teardown_ops: Vec<(u32, u16)> = teardown_msgs
        .iter()
        .map(|m| (m.object_id, m.opcode))
        .collect();
    assert_eq!(
        teardown_ops,
        vec![
            (14, WL_BUFFER_DESTROY),
            (13, WL_SHM_POOL_DESTROY),
            (12, WL_KEYBOARD_RELEASE),
            (11, WL_POINTER_RELEASE),
            (10, WL_SEAT_RELEASE),
            (8, XDG_TOPLEVEL_DESTROY),
            (7, XDG_SURFACE_DESTROY),
            (6, WL_SURFACE_DESTROY),
            (5, XDG_WM_BASE_DESTROY),
        ]
    );
}

#[cfg(not(unix))]
fn wayland_pull_event_queue_and_clean_teardown() {
    // Unix domain socketpair test runs on Linux and macOS; wire framing and
    // input decoding are already verified above on Windows.
}

fn window_runtime_event_codec_and_uses_window() {
    let all_events = [
        WindowEvent::Close,
        WindowEvent::Resize {
            width: 1920,
            height: 1080,
        },
        WindowEvent::KeyDown(WindowKey::Escape),
        WindowEvent::KeyDown(WindowKey::Enter),
        WindowEvent::KeyDown(WindowKey::Space),
        WindowEvent::KeyDown(WindowKey::Backspace),
        WindowEvent::KeyDown(WindowKey::Tab),
        WindowEvent::KeyDown(WindowKey::Left),
        WindowEvent::KeyDown(WindowKey::Right),
        WindowEvent::KeyDown(WindowKey::Up),
        WindowEvent::KeyDown(WindowKey::Down),
        WindowEvent::KeyDown(WindowKey::Char(u32::from(b'1'))),
        WindowEvent::KeyDown(WindowKey::Char(u32::from(b'm'))),
        WindowEvent::KeyDown(WindowKey::Code(42)),
        WindowEvent::KeyUp(WindowKey::Space),
        WindowEvent::KeyUp(WindowKey::Char(u32::from(b'a'))),
        WindowEvent::KeyUp(WindowKey::Code(99)),
        WindowEvent::PointerMove { x: 123.5, y: 456.25 },
        WindowEvent::PointerButton {
            button: PointerButton::Left,
            pressed: true,
        },
        WindowEvent::PointerButton {
            button: PointerButton::Right,
            pressed: false,
        },
        WindowEvent::PointerButton {
            button: PointerButton::Middle,
            pressed: true,
        },
        WindowEvent::PointerButton {
            button: PointerButton::Other(7),
            pressed: false,
        },
        WindowEvent::Redraw,
    ];
    for ev in all_events {
        let encoded = encode_window_event(ev);
        let decoded = decode_window_event(encoded);
        assert_eq!(decoded, ev, "event round-trip mismatch for {ev:?}");
    }

    // Default Window ops set `uses_window()` and do not falsely trigger `uses_gpu()`.
    let prog = scalar::passes(&lower(PULL_TRIANGLE_SOURCE.as_bytes()).unwrap());
    assert!(prog.uses_window(), "default Window ops must set uses_window()");
    assert!(
        !prog.uses_gpu(),
        "window-only program should not falsely trigger uses_gpu()"
    );

    // Custom `with Window(...)` handler does not touch the OS window runtime.
    let custom = r#"use std.window (Event, Win, Window)
use std.window

fn main() <Gpu, Diverge> {
  Window(
    create: fn(_t, _w, _h) { window.handle(1) },
    close: fn(_w) {},
    next_event: fn(_w: mut Win) -> Event { Event.close },
    request_redraw: fn(_w: mut Win) {},
    render: fn(_w: mut Win, _b) {},
    body: {
      window.open("Custom", 100, 100) { win: mut Win ->
        _ = window.next_event(mut win)
      }
    },
  )
}
"#;
    let custom_prog = scalar::passes(&lower(custom.as_bytes()).unwrap());
    assert!(
        !custom_prog.uses_window(),
        "custom with Window handler must not pull in OS window runtime"
    );
}

fn window_runtime_caps_wire_allocations_and_handles_truncation() {
    use std::io::{self, Cursor, Read, Write};

    struct MemStream {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl MemStream {
        fn new(bytes: Vec<u8>) -> Self {
            Self {
                input: Cursor::new(bytes),
                output: Vec::new(),
            }
        }
    }

    impl Read for MemStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for MemStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct CountingBackend {
        created: usize,
    }

    impl WindowBackend for CountingBackend {
        fn create(&mut self, _config: &WindowConfig) -> Result<u64, String> {
            self.created += 1;
            Ok(self.created as u64)
        }

        fn close(&mut self, _win_id: u64) {}

        fn next_event(&mut self, _win_id: u64) -> Result<WindowEvent, String> {
            Ok(WindowEvent::Close)
        }

        fn request_redraw(&mut self, _win_id: u64) {}

        fn window_size(&self, _win_id: u64) -> Option<(u32, u32)> {
            None
        }

        fn present_frame(
            &mut self,
            _win_id: u64,
            _clear_color: [f32; 4],
            _draws: &[HostDraw<'_>],
        ) -> Result<(), String> {
            Ok(())
        }
    }

    let words = |ws: &[u32]| -> Vec<u8> {
        let mut out = Vec::with_capacity(ws.len() * 4);
        for w in ws {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    };

    // Oversized length frames across every variable-length wire message must
    // terminate cleanly without panicking or attempting huge allocations.
    let oversized_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "create_title_u32_max",
            words(&[OP_WIN_CREATE, 640, 480, u32::MAX]),
        ),
        (
            "create_title_over_cap",
            words(&[OP_WIN_CREATE, 640, 480, (MAX_TITLE_BYTES + 1) as u32]),
        ),
        (
            "upload_mesh_u32_max",
            words(&[OP_WIN_UPLOAD_MESH, 3, u32::MAX]),
        ),
        (
            "upload_mesh_over_cap",
            words(&[OP_WIN_UPLOAD_MESH, 3, (MAX_MESH_BYTES + 1) as u32]),
        ),
        (
            "draw_uniform_u32_max",
            words(&[OP_WIN_DRAW, 1, 0, 1, 0, u32::MAX]),
        ),
        (
            "draw_uniform_over_cap",
            words(&[OP_WIN_DRAW, 1, 0, 1, 0, (MAX_UNIFORM_BYTES + 1) as u32]),
        ),
        (
            "pipeline_field_count_u32_max",
            words(&[
                OP_WIN_REGISTER_PIPELINE,
                GRAPHICS_SHADER_SPIRV,
                16,
                0,
                0,
                u32::MAX,
            ]),
        ),
        (
            "pipeline_field_count_over_cap",
            words(&[
                OP_WIN_REGISTER_PIPELINE,
                GRAPHICS_SHADER_SPIRV,
                16,
                0,
                0,
                (MAX_VERTEX_FIELDS + 1) as u32,
            ]),
        ),
        (
            "pipeline_spirv_vs_over_cap",
            words(&[
                OP_WIN_REGISTER_PIPELINE,
                GRAPHICS_SHADER_SPIRV,
                16,
                0,
                0,
                0,
                (MAX_SHADER_BYTES + 1) as u32,
                0,
            ]),
        ),
        (
            "pipeline_spirv_fs_u32_max",
            words(&[
                OP_WIN_REGISTER_PIPELINE,
                GRAPHICS_SHADER_SPIRV,
                16,
                0,
                0,
                0,
                0,
                u32::MAX,
            ]),
        ),
        (
            "pipeline_msl_entry_over_cap",
            words(&[
                OP_WIN_REGISTER_PIPELINE,
                GRAPHICS_SHADER_MSL,
                16,
                0,
                0,
                0,
                (MAX_ENTRY_BYTES + 1) as u32,
                0,
                0,
            ]),
        ),
        (
            "pipeline_msl_src_u32_max",
            words(&[
                OP_WIN_REGISTER_PIPELINE,
                GRAPHICS_SHADER_MSL,
                16,
                0,
                0,
                0,
                0,
                0,
                u32::MAX,
            ]),
        ),
    ];

    for (name, frame) in oversized_cases {
        let backend = serve_stream_with_backend(MemStream::new(frame), CountingBackend { created: 0 });
        assert_eq!(
            backend.created, 0,
            "oversized frame `{name}` must not create a window"
        );
    }

    // Truncated frames (valid lengths within caps, but EOF before payload ends)
    // must also exit cleanly without panicking or pre-allocating the full cap.
    let mut trunc_title = words(&[OP_WIN_CREATE, 640, 480, MAX_TITLE_BYTES as u32]);
    trunc_title.extend_from_slice(b"abc");
    let trunc_mesh = words(&[OP_WIN_UPLOAD_MESH, 3, MAX_MESH_BYTES as u32]);
    let trunc_header = words(&[OP_WIN_CREATE, 640]);
    let trunc_pipeline = words(&[
        OP_WIN_REGISTER_PIPELINE,
        GRAPHICS_SHADER_SPIRV,
        16,
        0,
        0,
        0,
        1024,
        1024,
    ]);

    for (name, frame) in [
        ("truncated_title", trunc_title),
        ("truncated_mesh", trunc_mesh),
        ("truncated_header", trunc_header),
        ("truncated_pipeline", trunc_pipeline),
    ] {
        let backend = serve_stream_with_backend(MemStream::new(frame), CountingBackend { created: 0 });
        assert_eq!(
            backend.created, 0,
            "truncated frame `{name}` must not create a window"
        );
    }
}

#[cfg(unix)]
struct RecordedDraw {
    vertex_count: u32,
    vertex_bytes: Vec<u8>,
    uniform_bytes: Vec<u8>,
    is_msl: bool,
    vertex_stride: u32,
}

#[cfg(unix)]
struct RecordedFrame {
    win_id: u64,
    clear_color: [f32; 4],
    draws: Vec<RecordedDraw>,
}

#[cfg(unix)]
struct MockWindowBackend {
    scripted: std::collections::VecDeque<WindowEvent>,
    created: Vec<(u64, WindowConfig)>,
    closed: Vec<u64>,
    redraw_requests: Vec<u64>,
    frames: Vec<RecordedFrame>,
    sizes: std::collections::HashMap<u64, (u32, u32)>,
    next_id: u64,
}

#[cfg(unix)]
impl MockWindowBackend {
    fn new(events: Vec<WindowEvent>) -> Self {
        Self {
            scripted: events.into_iter().collect(),
            created: Vec::new(),
            closed: Vec::new(),
            redraw_requests: Vec::new(),
            frames: Vec::new(),
            sizes: std::collections::HashMap::new(),
            next_id: 1,
        }
    }
}

#[cfg(unix)]
impl WindowBackend for MockWindowBackend {
    fn create(&mut self, config: &WindowConfig) -> Result<u64, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.sizes.insert(id, (config.width, config.height));
        self.created.push((id, config.clone()));
        Ok(id)
    }

    fn close(&mut self, win_id: u64) {
        self.sizes.remove(&win_id);
        self.closed.push(win_id);
    }

    fn next_event(&mut self, _win_id: u64) -> Result<WindowEvent, String> {
        Ok(self.scripted.pop_front().unwrap_or(WindowEvent::Close))
    }

    fn request_redraw(&mut self, win_id: u64) {
        self.redraw_requests.push(win_id);
    }

    fn window_size(&self, win_id: u64) -> Option<(u32, u32)> {
        self.sizes.get(&win_id).copied()
    }

    fn present_frame(
        &mut self,
        win_id: u64,
        clear_color: [f32; 4],
        draws: &[HostDraw<'_>],
    ) -> Result<(), String> {
        let recorded = draws
            .iter()
            .map(|d| {
                let (is_msl, vertex_stride) = match d.pipeline {
                    StoredPipeline::Spirv(p) => (false, p.spec.vertex_stride),
                    StoredPipeline::Msl(p) => (true, p.spec.vertex_stride),
                };
                RecordedDraw {
                    vertex_count: d.vertex_count,
                    vertex_bytes: d.vertex_bytes.to_vec(),
                    uniform_bytes: d.uniform_bytes.to_vec(),
                    is_msl,
                    vertex_stride,
                }
            })
            .collect();
        self.frames.push(RecordedFrame {
            win_id,
            clear_color,
            draws: recorded,
        });
        Ok(())
    }
}

#[cfg(unix)]
fn run_with_mock_window(
    exe_path: &std::path::Path,
    events: Vec<WindowEvent>,
) -> (std::process::Output, MockWindowBackend) {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    unsafe extern "C" {
        fn dup2(from: i32, to: i32) -> i32;
        fn fcntl(fd: i32, command: i32, argument: i32) -> i32;
    }
    const F_SETFD: i32 = 2;

    let (client_sock, server_sock) = UnixStream::pair().expect("UnixStream::pair");
    let backend = MockWindowBackend::new(events);
    let server_handle =
        std::thread::spawn(move || serve_stream_with_backend(server_sock, backend));

    let mut cmd = std::process::Command::new(exe_path);
    cmd.env("SMITH_WINDOW_FD", "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let from_fd = client_sock.as_raw_fd();
    unsafe {
        cmd.pre_exec(move || {
            if from_fd == WINDOW_FD {
                fcntl(WINDOW_FD, F_SETFD, 0);
            } else if dup2(from_fd, WINDOW_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().expect("spawn native window executable");
    drop(client_sock);
    let output = child.wait_with_output().expect("wait native window executable");
    let backend = server_handle.join().expect("join mock window server");
    (output, backend)
}

fn native_window_runtime_ipc_roundtrip_and_headless_fallback() {
    let Some(host) = Target::host() else {
        eprintln!("skipping native_window_runtime_ipc_roundtrip_and_headless_fallback: unknown host");
        return;
    };

    let full_source = r#"use std.console (Console, print)
use std.gpu (Frame, Vec2, Vec3, Vec4, vec2, vec3, vec4)
use std.gpu
use std.window (Button, Event, Key, Point, PointerButton, Size, Win, Window)
use std.window

struct Vertex {
  pos: Vec2
  color: Vec3
}
struct Uniforms { scale: f32 }
struct Inter { color: Vec3 }

fn main() <Window, Gpu, Console, Alloc, Diverge> {
  verts: [3]Vertex = [
    Vertex(pos: vec2(0.0, 0.5), color: vec3(1.0, 0.0, 0.0)),
    Vertex(pos: vec2(-0.5, -0.5), color: vec3(0.0, 1.0, 0.0)),
    Vertex(pos: vec2(0.5, -0.5), color: vec3(0.0, 0.0, 1.0)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      scaled = v.pos * u.scale
      pos_args: (Vec2, f32, f32) = (scaled, 0.0, 1.0)
      clip: Vec4 = Convert.convert(pos_args)
      (clip, Inter(color: v.color.rgb))
    },
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 {
      rgba_args: (Vec3, f32) = (inter.color.rgb, 1.0)
      rgba: Vec4 = Convert.convert(rgba_args)
      rgba
    },
  )
  window.open("Runtime Test", 640, 480) { win: mut Win ->
    loop {
      ev = window.next_event(mut win)
      match ev {
        .close {
          print("close")
          break
        }
        .resize(sz) { print("resize:{sz.width}x{sz.height}") }
        .key_down(.escape) { print("kd:esc") }
        .key_down(.enter) { print("kd:enter") }
        .key_down(.char('1')) { print("kd:char:1") }
        .key_down(.char('m')) { print("kd:char:m") }
        .key_down(.code(c)) { print("kd:code:{c}") }
        .key_up(.space) { print("ku:space") }
        .key_up(.char('a')) { print("ku:char:a") }
        .pointer_move(pt) { print("move:{pt.x},{pt.y}") }
        .pointer_button(pb) {
          match pb.button {
            .left { if pb.pressed { print("btn:left:down") } else { print("btn:left:up") } }
            .other(n) { if pb.pressed { print("btn:other:{n}:down") } else { print("btn:other:{n}:up") } }
            _ {}
          }
        }
        .redraw {
          window.render(mut win) { frame: mut Frame ->
            gpu.clear(mut frame, vec4(0.1, 0.2, 0.3, 1.0))
            gpu.draw(mut frame, pipe, tri, Uniforms(scale: 2.5))
          }
          window.request_redraw(mut win)
          print("rendered")
        }
        _ {}
      }
    }
  }
}
"#;

    let bytes = compile(full_source.as_bytes(), host)
        .unwrap_or_else(|e| panic!("failed to compile full window test for {}: {e:?}", host.name()));
    let tri_bytes = compile(PULL_TRIANGLE_SOURCE.as_bytes(), host)
        .unwrap_or_else(|e| panic!("failed to compile triangle for {}: {e:?}", host.name()));

    let dir = std::env::temp_dir().join(format!("smith_window_ipc_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let exe_path = dir.join(host.executable_name("win_ipc_test"));
    let tri_path = dir.join(host.executable_name("win_tri_test"));
    std::fs::write(&exe_path, &bytes).expect("write full executable");
    std::fs::write(&tri_path, &tri_bytes).expect("write triangle executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");
        std::fs::set_permissions(&tri_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");
    }

    // 1. Headless fallback (no SMITH_WINDOW_FD): exits cleanly with `.close`, no hang.
    let mut headless_cmd = std::process::Command::new(&exe_path);
    headless_cmd.env_remove("SMITH_WINDOW_FD");
    let headless_out = crate::clock::output_within(&mut headless_cmd, true).expect("run headless");
    assert!(
        headless_out.status.success(),
        "headless window fallback failed: {:?}",
        headless_out.status
    );
    assert_eq!(String::from_utf8_lossy(&headless_out.stdout), "close\n");

    let mut headless_tri = std::process::Command::new(&tri_path);
    headless_tri.env_remove("SMITH_WINDOW_FD");
    let tri_out = crate::clock::output_within(&mut headless_tri, true).expect("run headless tri");
    assert!(tri_out.status.success());

    // 2. End-to-end IPC round-trip over Unix socketpair with MockWindowBackend.
    #[cfg(unix)]
    {
        let scripted = vec![
            WindowEvent::Resize {
                width: 1024,
                height: 768,
            },
            WindowEvent::KeyDown(WindowKey::Escape),
            WindowEvent::KeyDown(WindowKey::Enter),
            WindowEvent::KeyDown(WindowKey::Char(u32::from(b'1'))),
            WindowEvent::KeyDown(WindowKey::Char(u32::from(b'm'))),
            WindowEvent::KeyDown(WindowKey::Code(42)),
            WindowEvent::KeyUp(WindowKey::Space),
            WindowEvent::KeyUp(WindowKey::Char(u32::from(b'a'))),
            WindowEvent::PointerMove { x: 12.5, y: 24.0 },
            WindowEvent::PointerButton {
                button: PointerButton::Left,
                pressed: true,
            },
            WindowEvent::PointerButton {
                button: PointerButton::Other(5),
                pressed: false,
            },
            WindowEvent::Redraw,
            WindowEvent::Close,
        ];
        let (out, backend) = run_with_mock_window(&exe_path, scripted);
        assert!(
            out.status.success(),
            "IPC window run failed: status={:?}, stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).expect("UTF-8 stdout");
        assert_eq!(
            stdout,
            "resize:1024x768\nkd:esc\nkd:enter\nkd:char:1\nkd:char:m\nkd:code:42\nku:space\nku:char:a\nmove:12.5,24.0\nbtn:left:down\nbtn:other:5:up\nrendered\nclose\n"
        );
        assert_eq!(
            backend.created,
            vec![(1, WindowConfig::new("Runtime Test", 640, 480))]
        );
        assert_eq!(backend.redraw_requests, vec![1]);
        assert_eq!(backend.closed, vec![1]);
        assert_eq!(backend.frames.len(), 1);
        let frame = &backend.frames[0];
        assert_eq!(frame.win_id, 1);
        assert!((frame.clear_color[0] - 0.1).abs() < 1e-5);
        assert!((frame.clear_color[1] - 0.2).abs() < 1e-5);
        assert!((frame.clear_color[2] - 0.3).abs() < 1e-5);
        assert!((frame.clear_color[3] - 1.0).abs() < 1e-5);
        assert_eq!(frame.draws.len(), 1);
        let draw = &frame.draws[0];
        assert_eq!(draw.vertex_count, 3);
        assert_eq!(draw.vertex_stride, 20);
        assert_eq!(draw.vertex_bytes.len(), 60);
        assert_eq!(draw.is_msl, cfg!(target_os = "macos"));
        assert!(draw.uniform_bytes.len() >= 16);
        assert_eq!(&draw.uniform_bytes[0..4], &2.5f32.to_le_bytes());

        // Also run PULL_TRIANGLE_SOURCE end-to-end with Redraw + Escape.
        let (tri_ipc_out, tri_backend) = run_with_mock_window(
            &tri_path,
            vec![WindowEvent::Redraw, WindowEvent::KeyDown(WindowKey::Escape)],
        );
        assert!(tri_ipc_out.status.success());
        assert_eq!(
            tri_backend.created,
            vec![(1, WindowConfig::new("Triangle", 800, 600))]
        );
        assert_eq!(tri_backend.frames.len(), 1);
        assert_eq!(tri_backend.frames[0].draws.len(), 1);
        assert_eq!(tri_backend.frames[0].draws[0].vertex_count, 3);
        assert_eq!(tri_backend.closed, vec![1]);
    }

    let _ = std::fs::remove_dir_all(&dir);
}
