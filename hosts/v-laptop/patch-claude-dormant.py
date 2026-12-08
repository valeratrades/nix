#!/usr/bin/env python3
"""Dormancy: a settled claude out of sight blocks until it is needed again, so the RAM claude_sessions reclaims from it stays
free while its screen and every bit of in-process state stay as they were (claude-dormant.mjs; the policy is claude_sessions',
home/scripts/claude_sessions/README.md "Dormancy").

The Ink renderer module (TUI only, loaded at start-up) gives up its license header to import claude-dormant.mjs. Same-length
overwrite, so Bun's compiled-ELF trailer offsets stay valid; takes effect only through detach-claude-bytecode.py.

Usage: patch-claude-dormant.py <binary> <claude-dormant.mjs>
Invoked from: hosts/v-laptop/patched-claude-code.nix (overrideAttrs.postFixup).
"""
import re
import struct
import sys

THIS_FILE = "hosts/v-laptop/patch-claude-dormant.py (in your nix config)"
TRAILER = b"\n---- Bun! ----\n"
RECORD = 52
RENDERER = b'process.on("SIGWINCH",this.handleWinch)'


def die(msg: str) -> None:
	sys.stderr.write(
		"\n"
		"================================================================================\n"
		"  claude-code dormancy patch FAILED\n"
		"================================================================================\n"
		f"  {msg}\n"
		"\n"
		"  Upstream has likely changed the Ink renderer or the module layout.\n"
		f"  1. Edit {THIS_FILE}\n"
		"  2. Find the module that is loaded once the TUI starts (the renderer registers its\n"
		"     SIGWINCH handler) and splice the import into its license header.\n"
		"================================================================================\n"
	)
	sys.exit(1)


def modules(data: bytes) -> dict[str, slice]:
	e_shoff, = struct.unpack_from("<Q", data, 0x28)
	e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 0x3A)
	strtab_off = struct.unpack_from("<IIQQQQIIQQ", data, e_shoff + e_shstrndx * e_shentsize)[4]
	for i in range(e_shnum):
		sh = struct.unpack_from("<IIQQQQIIQQ", data, e_shoff + i * e_shentsize)
		if data[strtab_off + sh[0]:data.index(b"\0", strtab_off + sh[0])] == b".bun":
			base, size = sh[4] + 8, sh[5]
			break
	else:
		die("no .bun section in the ELF")
	trailer = base + size - 8 - len(TRAILER)
	if data[trailer:trailer + len(TRAILER)] != TRAILER:
		die("bun trailer not at the end of the .bun payload")
	table_off, table_len = struct.unpack_from("<II", data, trailer - 24)
	out = {}
	for i in range(table_len // RECORD):
		rec = base + table_off + i * RECORD
		(name_off, name_len), (src_off, src_len) = struct.unpack_from("<II", data, rec), struct.unpack_from("<II", data, rec + 8)
		out[data[base + name_off:base + name_off + name_len].decode()] = slice(base + src_off, base + src_off + src_len)
	return out


binary, mjs = sys.argv[1:3]
with open(binary, "rb") as f:
	data = bytearray(f.read())
original_len = len(data)
graph = modules(data)
renderers = [name for name, s in graph.items() if RENDERER in data[s]]
if len(renderers) != 1:
	die(f"expected the Ink renderer in 1 module, found {renderers}")
src = bytes(data[graph[renderers[0]]])
header = re.match(rb"// @bun @bytecode\n(// [^\n]*\n|\n)*", src)
if header is None or b"Anthropic PBC" not in header.group(0):
	die(f"license header of {renderers[0]} not where expected")
code = b'// @bun @bytecode\nimport("' + mjs.encode() + b'");'
if len(code) + 1 > header.end():
	die(f"{renderers[0]}: the import outgrows the license header by {len(code) + 1 - header.end()} bytes")
data[graph[renderers[0]]] = code.ljust(header.end() - 1) + b"\n" + src[header.end():]
print(f"patched dormancy into {renderers[0]}", file=sys.stderr)

assert len(data) == original_len, "overwrite must preserve byte length"
with open(binary, "wb") as f:
	f.write(data)
