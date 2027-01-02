//! The file of JavaScript that loads a module and supplies the functions it
//! imports. The compiler knows no host: this is what a host with a JavaScript
//! entry needs, and it supplies each import the module has from the list of
//! them, and no other. It runs under `node`, which is the host of the tests.

/// The JavaScript that loads the module beside it, which has these imports,
/// named by the effect and the operation.
pub fn script(imports: &[(&str, &str)]) -> String {
    let mut out = String::from(
        r#"// Written by smith. It loads the module beside it and runs its `main`.
"use strict";
const fs = require("fs");
let memory;
"#,
    );
    if imports.contains(&("fetch", "send")) {
        out.push_str(FETCH);
    }
    out.push_str("const imports = {\n");
    let mut effects: Vec<&str> = Vec::new();
    for (effect, _) in imports {
        if !effects.contains(effect) {
            effects.push(effect);
        }
    }
    for effect in effects {
        out.push_str(&format!("  {effect}: {{\n"));
        for (of, operation) in imports {
            if *of == effect {
                out.push_str(&operation_script(of, operation));
            }
        }
        out.push_str("  },\n");
    }
    out.push_str(
        r#"};
const bytes = fs.readFileSync(__filename.replace(/\.js$/, ".wasm"));
const instance = new WebAssembly.Instance(new WebAssembly.Module(bytes), imports);
memory = instance.exports.memory;
// A program that ends before `main` does, as one does that the host refuses it
// memory, leaves its status, and the module traps.
try {
  instance.exports.main();
  process.exitCode = 0;
} catch (error) {
  const status = instance.exports.status();
  if (status < 0) throw error;
  process.exitCode = status;
}
"#,
    );
    out
}

/// What the host keeps for the operations of `fetch`: the answer of the last
/// request, and the program a child of `node` runs to make one. The request is
/// the host, the port, and the most bytes of body, each ended by a line feed, and
/// then the request as it is written. The child connects, writes it, and gives
/// what the server writes until it ends or until it has written more than the
/// most the module holds, which is the body, the head, and what its framing adds.
const FETCH: &str = r#"let answer = Buffer.alloc(0);
const fetchScript = `
const net = require("net");
const chunks = [];
process.stdin.on("data", (d) => chunks.push(d));
process.stdin.on("end", () => {
  const input = Buffer.concat(chunks);
  let at = 0;
  const lines = [];
  for (let k = 0; k < 3; k++) {
    const end = input.indexOf(10, at);
    lines.push(input.subarray(at, end).toString());
    at = end + 1;
  }
  const [host, port, most] = lines;
  const cap = Number(most) * 8 + 65536;
  const request = input.subarray(at);
  const socket = net.connect({ host, port: Number(port) });
  const got = [];
  let held = 0;
  let done = false;
  const finish = (status) => {
    if (done) return;
    done = true;
    process.stdout.write(Buffer.concat(got), () => process.exit(status));
  };
  socket.on("connect", () => socket.write(request));
  socket.on("data", (d) => {
    got.push(d);
    held += d.length;
    if (held > cap) {
      socket.destroy();
      finish(0);
    }
  });
  socket.on("end", () => finish(0));
  socket.on("close", () => finish(0));
  socket.on("error", (e) => {
    if (held > 0) finish(0);
    else process.exit(["ECONNREFUSED", "ENOTFOUND", "EHOSTUNREACH"].includes(e.code) ? 1 : 2);
  });
});
`;
"#;

/// The function that supplies an operation of an effect.
fn operation_script(effect: &str, operation: &str) -> String {
    match (effect, operation) {
        // Writes `length` bytes at `address` to standard output, when `to` is
        // 1, and to standard error, when it is 2.
        ("console", "print") => r#"    print(to, address, length) {
      const text = new Uint8Array(memory.buffer, address, length);
      let written = 0;
      while (written < length) {
        try {
          written += fs.writeSync(to, text, written, length - written);
        } catch (error) {
          if (error.code !== "EAGAIN") throw error;
        }
      }
    },
"#
        .to_string(),
        // Reads at most `length` bytes from standard input into `address` and
        // returns how many were read, 0 at the end of input, or -1 on error.
        ("console", "read") => r#"    read(address, length) {
      if (length === 0) return 0;
      const bytes = new Uint8Array(memory.buffer, address, length);
      while (true) {
        try {
          return fs.readSync(0, bytes, 0, length, null);
        } catch (error) {
          if (error.code === "EAGAIN") continue;
          if (error.code === "EOF") return 0;
          return -1;
        }
      }
    },
"#
        .to_string(),
        // Fills `length` bytes at `address` with bytes nobody can predict, in
        // pieces of at most 65536, which is the most `getRandomValues` takes,
        // and says whether it did: 0 when it did, and 1 when the host refused.
        ("entropy", "fill") => r#"    fill(address, length) {
      try {
        for (let at = 0; at < length; at += 65536) {
          const piece = Math.min(65536, length - at);
          globalThis.crypto.getRandomValues(new Uint8Array(memory.buffer, address + at, piece));
        }
        return 0;
      } catch (error) {
        return 1;
      }
    },
"#
        .to_string(),
        // Makes the request that the `length` bytes at `address` hold, with a
        // child of `node`, which the call waits for, and says how long the answer
        // is, or minus 1 when no server was reached and minus 2 for any other
        // failure.
        ("fetch", "send") => r#"    send(address, length) {
      const request = Buffer.from(new Uint8Array(memory.buffer, address, length));
      const child = require("child_process").spawnSync(process.execPath, ["-e", fetchScript], {
        input: request,
        maxBuffer: 1 << 30,
      });
      answer = Buffer.alloc(0);
      if (child.error || child.status === null) return -2;
      if (child.status !== 0) return -child.status;
      answer = child.stdout;
      return answer.length;
    },
"#
        .to_string(),
        // Copies the answer of the last request to `address`.
        ("fetch", "take") => r#"    take(address) {
      new Uint8Array(memory.buffer, address, answer.length).set(answer);
      answer = Buffer.alloc(0);
    },
"#
        .to_string(),
        // Default SQL host stub when no database is attached: returns -38 (ENOSYS).
        ("sql", "send") => r#"    send(_address, _length) {
      return -38;
    },
"#
        .to_string(),
        // Default SQL host take stub (no-op).
        ("sql", "take") => r#"    take(_address, _length) {},
"#
        .to_string(),
        // Default telemetry host stubs (no-op when no collector is attached).
        ("telemetry", "emit") => r#"    emit(_address, _length) {},
"#
        .to_string(),
        ("telemetry", "span_enter") => r#"    span_enter(_address, _length) {
      return 0;
    },
"#
        .to_string(),
        ("telemetry", "span_exit") => r#"    span_exit(_span_id) {},
"#
        .to_string(),
        _ => panic!("no host supplies the operation {operation} of {effect}"),
    }
}
