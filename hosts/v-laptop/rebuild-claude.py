#!/usr/bin/env python3
"""Rebuild claude-code's executable from its (patched) module sources with the bun it ships, so patched modules get bytecode.

The patch-claude-*.py scripts edit module sources in place. Upstream's executable carries one linked bytecode payload
(JSC::BytecodeLinkEncoder) for all modules plus a prelinked module graph, and bun ignores any module's bytecode that
lies outside that payload; so an edited module can only run from source (~450ms of parsing at every start) unless the
whole payload is rebuilt. This does that: extracts every module, bundles them again with `Bun.build` (rebuild-claude.mjs)
under upstream's compile options, records a bytecode-order profile by starting the result (offline it stops at the
connectivity check, past module loading), and builds once more with that profile.

The bun is the claude ELF itself with its standalone trailer broken: the exact bun, and JavaScriptCore, upstream built with.

Usage: rebuild-claude.py <original> <patched> <rebuild-claude.mjs>   # rewrites <patched>
"""
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile

TRAILER = b"\n---- Bun! ----\n"
RECORD = 52
SHDR = "<IIQQQQIIQQ"
# Offsets.flags bits (oven-sh/bun src/standalone_graph/StandaloneModuleGraph.rs `Flags`)
AUTOLOAD_OFF = {"autoloadDotenv": 1 << 0, "autoloadBunfig": 1 << 1, "autoloadTsconfig": 1 << 2, "autoloadPackageJson": 1 << 3}
SOURCE_HASHES, BUILTIN_BYTECODE, STRING_TABLE, STARTUP_COUNT, MODINFO_TABLE = 1 << 5, 1 << 6, 1 << 7, 1 << 8, 1 << 9
PRELINKED, RUNTIME_OPTIONS = 1 << 11, 1 << 12
HAS_JIT_POLICY = 2
LOADER_JS = 1


def die(msg):
	sys.stderr.write(
		"\n"
		"================================================================================\n"
		"  claude-code rebuild FAILED\n"
		"================================================================================\n"
		f"  {msg}\n"
		"\n"
		"  Upstream bun likely changed the standalone module-graph layout or a compile option;\n"
		"  re-derive it from oven-sh/bun src/standalone_graph/StandaloneModuleGraph.rs.\n"
		"================================================================================\n"
	)
	sys.exit(1)


class Graph:
	def __init__(self, data):
		e_shoff, = struct.unpack_from("<Q", data, 0x28)
		e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 0x3A)
		strtab = struct.unpack_from(SHDR, data, e_shoff + e_shstrndx * e_shentsize)[4]
		sections = [struct.unpack_from(SHDR, data, e_shoff + i * e_shentsize) for i in range(e_shnum)]
		bun = [s for s in sections if data[strtab + s[0]:data.index(b"\0", strtab + s[0])] == b".bun"]
		if len(bun) != 1:
			die(f"{len(bun)} .bun sections")
		sec_off, sec_size = bun[0][4], bun[0][5]
		self.data, self.base = data, sec_off + 8
		self.trailer_at = end = self.base + sec_size - 8
		self.trailer_at -= len(TRAILER)
		if data[end - len(TRAILER):end] != TRAILER:
			die("bun trailer not at the end of the .bun payload")
		_, modules_off, modules_len, self.entry, argv_off, argv_len, self.flags = struct.unpack_from("<QIIIIII", data, end - len(TRAILER) - 32)
		self.exec_argv = data[self.base + argv_off:self.base + argv_off + argv_len].decode()
		self.modules = []
		for i in range(modules_len // RECORD):
			rec = self.base + modules_off + i * RECORD
			ptr = lambda k: (lambda off, length: data[self.base + off:self.base + off + length])(*struct.unpack_from("<II", data, rec + 8 * k))
			self.modules.append((ptr(0).decode().removeprefix("/$bunfs/root/"), ptr(1), rec + 48))
		self.jit_policy = None
		u32 = lambda at: struct.unpack_from("<I", data, self.base + at)[0]
		at = modules_off + modules_len + (4 * len(self.modules) if self.flags & SOURCE_HASHES else 0)
		if self.flags & BUILTIN_BYTECODE:
			at += 4 + 12 * u32(at)
		at += 8 * bool(self.flags & STRING_TABLE) + 4 * bool(self.flags & STARTUP_COUNT) + 8 * bool(self.flags & MODINFO_TABLE)
		if self.flags & PRELINKED:
			at += 12 + 4 * u32(at + 8)
		if self.flags & RUNTIME_OPTIONS and u32(at) & HAS_JIT_POLICY:
			self.jit_policy = struct.unpack("<f", struct.pack("<I", u32(at + 4)))[0]

	def loader_flags(self, rec):
		return self.data[rec:rec + 4]


original_path, patched_path, build_script = sys.argv[1:4]
original = open(original_path, "rb").read()
upstream = Graph(original)
patched = Graph(open(patched_path, "rb").read())
if [m[0] for m in upstream.modules] != [m[0] for m in patched.modules]:
	die("patching changed the module list")
if upstream.modules[upstream.entry][0] != "cli":
	die(f"entry module is {upstream.modules[upstream.entry][0]!r}, expected 'cli'")

work = tempfile.mkdtemp()
bun = os.path.join(work, "bun")
with open(bun, "wb") as f:
	f.write(original[:upstream.trailer_at] + b"\n---- Nop! ----\n" + original[upstream.trailer_at + len(TRAILER):])
os.chmod(bun, 0o755)

tree = os.path.join(work, "tree")
files = []
for name, contents, rec in patched.modules:
	path = os.path.join(tree, name)
	os.makedirs(os.path.dirname(path), exist_ok=True)
	with open(path, "wb") as f:
		f.write(contents)
	if patched.loader_flags(rec)[1] != LOADER_JS:
		files.append(name)

config_path = os.path.join(work, "config.json")
outfile = os.path.join(work, "out", "cli") # the entry module's name is the outfile's
env = {**os.environ, "HOME": os.path.join(work, "home"), "BUN_INSTALL_CACHE_DIR": os.path.join(work, "cache")}
os.makedirs(env["HOME"])


def build(order):
	with open(config_path, "w") as f:
		json.dump({
			"root": tree,
			"outfile": outfile,
			"files": files,
			"execArgv": upstream.exec_argv.split(" ") if upstream.exec_argv else [],
			"jitPolicy": upstream.jit_policy,
			**{option: not upstream.flags & bit for option, bit in AUTOLOAD_OFF.items()},
			"bytecodeOrder": order,
		}, f)
	p = subprocess.run([bun, build_script, config_path], env=env, capture_output=True, text=True)
	if p.returncode:
		die(f"Bun.build failed:\n{p.stdout}\n{p.stderr}")
	data = bytearray(open(outfile, "rb").read())
	rebuilt = Graph(bytes(data))
	upstream_flags = {name: upstream.loader_flags(rec) for name, _, rec in upstream.modules}
	for name, _, rec in rebuilt.modules: # Bun.build records embedded files as `file`; claude reads some as text, napi
		if name in files:
			data[rec:rec + 4] = upstream_flags[name]
	missing = set(files) - {name for name, _, _ in rebuilt.modules}
	if missing:
		die(f"embedded files lost in the rebuild: {sorted(missing)[:5]}")
	with open(outfile, "wb") as f:
		f.write(data)
	return rebuilt


build(None)
order = os.path.join(work, "claude.order")
subprocess.run(["script", "-qfec", f"timeout -k 5 -s INT 30 {outfile}", "/dev/null"], env={**env, "TERM": "xterm-256color", "BUN_BYTECODE_ORDER_OUT": order},
	stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) # exits non-zero offline; the profile is what counts
if not os.path.exists(order) or os.path.getsize(order) < 1 << 20:
	die("recording the bytecode-order profile produced no profile")
rebuilt = build(order)
if rebuilt.flags != upstream.flags:
	die(f"rebuilt module-graph flags {rebuilt.flags:#x} differ from upstream's {upstream.flags:#x}")
shutil.copyfile(outfile, patched_path)
shutil.rmtree(work)
print(f"rebuilt claude from {len(patched.modules)} modules with bytecode", file=sys.stderr)
