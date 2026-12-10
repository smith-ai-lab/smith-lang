---
type: specification
title: Platform layer
description: The compiler-owned OS runtime shims for windowing, GPU surfaces, and native platform integration.
---

# Platform layer

Each platform needs a small set of compiler-owned OS hooks for a window, a GPU surface, input, and audio.

| Platform | Window and input | GPU | Linking |
| --- | --- | --- | --- |
| macOS, iOS | AppKit or UIKit through the Objective-C runtime's C functions | Metal | Dynamic to system libraries. iOS builds are ahead-of-time only |
| Linux | Wayland or X11 socket protocol | Vulkan | Static possible without a GPU |
| Windows | Win32 through system DLLs | Vulkan | Dynamic to system DLLs |
| Android | NDK native activity, JNI for the rest | Vulkan | Dynamic, plus a manifest |

`smith --watch` keeps the socket a program listens on from one run to the next, and nothing a program can see says so: no effect, no operation of `Net`, no parameter of `listen`, and no flag a program reads.

- **Only a program that `smith --watch` builds can keep one.** The library `smith --watch` builds a run with is the standard library with `std.net` changed: lines are put into `system_listen_on`, `system_accept`, and `system_read`, and the functions of `bootstrap/src/net_watched.smith` follow the module. A program that `smith build`, `smith run`, or `smith <Tasks>` builds is built with the module as it is in `std/net.smith`, so it is the same bytes as it was before this was built, for every target, and looks at nothing that is not its own. `smith --watch build` and `smith --watch check` write no program that keeps a socket either.
- **A run is started with a socket at descriptor 3, and only that kind of run looks at it.** `listen_on` writes `listen <host> <port>` to the socket and reads the answer with `recvmsg`, which gives the descriptor of the socket that `smith --watch` keeps for the address, made the first time it is asked for and given again to each run after it, or the system's error number when it cannot be made. A run that finds nothing at descriptor 3, as one started by hand is, listens as any program does. `accept` looks at the socket before it takes a connection and gives `.closed` once `smith --watch` has closed its end. Every `read` of a connection from then on gives `.closed` too, before it looks for bytes, and a read that would wait waits for a queue of its own, an `epoll` of Linux or a `kqueue` of macOS, that holds the connection and the socket at descriptor 3, so a closing of the socket wakes it.
- **How a run is stopped.** `smith --watch` closes its end of the socket and makes a connection to each socket the run listens on, so that a run that waits in `accept` is woken, looks, and leaves the connection in the socket for the next run. It then waits up to ten seconds for the run to answer the requests it has read and end, and kills it after that, saying so on standard error. A run that listens on nothing is killed at once.
- **What it adds to the compiler** is the kernel call `recvmsg`, which on macOS is imported only by a program that asks for it, so a program built any other way imports what it did, and `__address_of`, which gives the address of a list's bytes as a `Nat`, so that the library writes the message the call reads in its own bytes, laid out as each kernel's header says. Windows has none of this.

`smith test` records the choices a [property](../language/properties.md) draws, and nothing a program can see says so: `bits` keeps its signature and gives the same bits of a key that is not given to a property.

- **Only the program of the tests is built with it.** The library `smith test` builds its program with is the standard library with `std.random` changed, as `smith --watch` changes `std.net`: a `Key` holds two more words, its place in the tree of splits and the address of the table of the run, `split` gives the keys at `2p + 1` and `2p + 2` of the key at `p`, and `bits` of a key with a table asks `__choice(record, place, drawn)`, and the functions of `bootstrap/src/random_tested.smith` follow the module. A program that `smith build`, `smith run`, `smith --watch`, or `smith <Tasks>` builds is built with the module as it is in `std/random.smith`, so it is the same bytes as it was before this was built.
- **`__choice` is the one place a function with no effect writes memory, and only a table the program of the tests owns.** Only `std/` may call it, and it is lowered to loads and stores. The table is a list of words: how many entries it holds, how many it has room for, 256, and how many choices the run has drawn, then three words for each entry, a place, its choice, and the number of the draw that read it, or 0. An entry of the place gives its choice, and a place with none is given what Threefry draws, which is put in a new entry while the table has room.
- **How a property is run and shrunk.** The run `i` of a property is given the key `threefry((4, i), (seed, 0))` at place 0, from 0 up to 99, until one fails. The choices of a failure, in the order they were drawn, are shrunk in passes, and a pass tries each choice in turn in no more than 128 replays. A choice no greater than 64 is set to each value below it, from 0 up, and the first that fails is kept. A greater choice is set to its lowest bits, 0 of them and then one more each time, until one fails, and is then bisected: the midpoint of the greatest value known to pass and the least known to fail is tried, until the two are next to each other. A run is kept when it fails and its choices come before those it shrinks, fewer of them or as many with the first that differs less. The passes end when one keeps nothing, and the least failure is run once more, as the one the run says.
