// Bun.build of claude's extracted module tree; driven by rebuild-claude.py, which passes upstream's compile options.
const fs = require("fs"), path = require("path");
const c = JSON.parse(fs.readFileSync(Bun.argv[2], "utf8"));
const walk = d => fs.readdirSync(d, { withFileTypes: true }).flatMap(e => e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)]);
const files = new Set(c.files.map(f => path.join(c.root, f)));
const entry = path.join(c.root, "cli");
// embedded by name: code reaches them through "/$bunfs/root/<name>" strings, not imports
const assets = path.join(c.root, "__embedded_files.js");
fs.writeFileSync(assets, [...files].map((f, i) => "import f" + i + " from " + JSON.stringify(f) + " with { type: 'file' };").join("\n")
  + "\nexport default [" + [...files].map((_, i) => "f" + i).join(",") + "];\n");
// chunks get bundled again; other JS modules (worker, napi shims) keep their paths as entrypoints
const entrypoints = [entry, assets, ...walk(c.root).filter(f => f !== entry && f !== assets && !files.has(f) && !/\/chunk-[a-z0-9]+\.js$/.test(f))];
const r = await Bun.build({
  entrypoints,
  root: c.root,
  target: "bun",
  format: "esm",
  splitting: true,
  bytecode: true,
  minify: { whitespace: true, syntax: true },
  naming: { entry: "[dir]/[name].[ext]", chunk: "chunk-[hash].[ext]", asset: "[name].[ext]" },
  compile: {
    outfile: c.outfile,
    execArgv: c.execArgv,
    autoloadDotenv: c.autoloadDotenv, autoloadBunfig: c.autoloadBunfig, autoloadTsconfig: c.autoloadTsconfig, autoloadPackageJson: c.autoloadPackageJson,
    ...(c.jitPolicy === null ? {} : { jitPolicy: c.jitPolicy }),
    ...(c.bytecodeOrder === null ? {} : { bytecodeOrder: c.bytecodeOrder }),
  },
  plugins: [{ name: "bunfs", setup(b) {
    b.onResolve({ filter: /^\/\$bunfs\/root\// }, a => ({ path: path.join(c.root, a.path.slice("/$bunfs/root/".length)) }));
    const js = a => ({ contents: fs.readFileSync(a.path, "utf8").replaceAll('import.meta.require("/$bunfs/root/', 'require("/$bunfs/root/'), loader: "js" }); // import.meta.require is invisible to the bundler
    b.onLoad({ filter: /\/cli$/ }, js);
    b.onLoad({ filter: /\.m?js$/ }, a => files.has(a.path) ? undefined : js(a));
  } }],
});
if (!r.success) {
  for (const l of r.logs) console.error(String(l));
  process.exit(1);
}
