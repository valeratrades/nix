// Dormancy (home/scripts/claude_sessions/README.md, "Dormancy"): SIGUSR1 blocks the main thread in poll(2) until the tty has
// input, a socket this process listens on (peer messaging) has a connection queued, or a signal lands (SIGUSR2: its window was
// shown). Nothing runs meanwhile, so what claude_sessions pushes out to swap stays out; the event loop then carries on where it stopped.
// Loaded through the import patch-claude-dormant.py splices into the Ink renderer.
import fs from "node:fs";
import { dlopen, FFIType, ptr, read } from "bun:ffi";

const { symbols: libc } = dlopen("libc.so.6", {
	poll: { args: [FFIType.ptr, FFIType.u64, FFIType.i32], returns: FFIType.i32 },
	madvise: { args: [FFIType.u64, FFIType.u64, FFIType.i32], returns: FFIType.i32 },
	__errno_location: { args: [], returns: FFIType.ptr },
});
const POLLIN = 1, EINTR = 4, ENOMEM = 12, MADV_WILLNEED = 3;
const errno = () => read.i32(libc.__errno_location());

function listening() {
	const inodes = new Set();
	for (const [table, inode, listens] of [["unix", 6, "00010000"], ["tcp", 9, "0A"], ["tcp6", 9, "0A"]]) // flags / st column 3
		for (const f of fs.readFileSync(`/proc/net/${table}`, "utf8").trim().split("\n").slice(1).map((l) => l.trim().split(/\s+/)))
			if (f[3] === listens) inodes.add(`socket:[${f[inode]}]`);
	return fs.readdirSync("/proc/self/fd").map(Number).filter((fd) => {
		try {
			return inodes.has(fs.readlinkSync(`/proc/self/fd/${fd}`));
		} catch (e) {
			if (e.code === "ENOENT") return false; // the fd readdirSync listed /proc/self/fd through, closed since
			throw e;
		}
	});
}

process.on("SIGUSR1", () => {
	Bun.gc(true); // what survives is all swap has to hold
	const fds = [0, ...listening()];
	const set = new Uint8Array(8 * fds.length), view = new DataView(set.buffer); // struct pollfd { int fd; short events, revents; }
	fds.forEach((fd, i) => (view.setInt32(8 * i, fd, true), view.setInt16(8 * i + 4, POLLIN, true)));
	if (libc.poll(ptr(set), fds.length, -1) < 0 && errno() !== EINTR) throw Error(`dormant poll: errno ${errno()}`);
	// one readahead of everything swapped out: ~0.5 s to the first keystroke's echo, against ~2.7 s faulting it in page by page
	for (const map of fs.readFileSync("/proc/self/maps", "utf8").trim().split("\n")) {
		const [range, perms, , , inode] = map.split(/\s+/);
		if (!perms.startsWith("rw") || inode !== "0") continue;
		const [start, end] = range.split("-").map((h) => parseInt(h, 16));
		if (libc.madvise(start, end - start, MADV_WILLNEED) !== 0 && errno() !== ENOMEM) // ENOMEM: another thread unmapped it since
			throw Error(`madvise ${range}: errno ${errno()}`);
	}
});
process.on("SIGUSR2", () => {}); // its delivery is what interrupts the poll
