import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(here, "..");
const tauri = JSON.parse(fs.readFileSync(path.join(appRoot, "src-tauri", "tauri.conf.json"), "utf8"));
const pkg = JSON.parse(fs.readFileSync(path.join(appRoot, "package.json"), "utf8"));

test("desktop builds keep interface and isolation checks without model runtime preparation", () => {
	assert.equal(pkg.version, tauri.version, "package/tauri 版本必须一致");
	assert.match(pkg.scripts["check:skill-reference"], /generate-skill-reference\.mjs\s+--check/);
	assert.match(pkg.scripts["test:build-consistency"], /build-consistency\.test\.mjs/);
	for (const key of ["build", "build:daily", "build:review"]) {
		assert.match(pkg.scripts[key], /^npm run check:skill-reference && npm run test:build-consistency && /);
		assert.doesNotMatch(pkg.scripts[key], /prepare:pi-runtime|verify:pi-runtime/);
	}
	assert.match(pkg.scripts.build, /build-review\.mjs --installer$/);
	assert.match(pkg.scripts["build:daily"], /build-review\.mjs --daily$/);
	assert.match(pkg.scripts["build:review"], /build-review\.mjs$/);
	const wrapper = fs.readFileSync(path.join(appRoot, "scripts", "build-review.mjs"), "utf8");
	assert.match(wrapper, /--remap-path-prefix=/);
	assert.match(wrapper, /\/experimental:deterministic/);
	assert.match(wrapper, /\/pathmap:/);
	assert.match(wrapper, /\[target, '\/target'\]/);
	assert.match(wrapper, /installer \? \['--bundles', 'nsis'\] : \['--no-bundle'\]/);
	assert.match(wrapper, /review \? \['--features', 'desktop-review'\] : \[\]/);
	assert.match(wrapper, /verifyFile\(join\(release, 'workbench\.exe'\)\)/);
	assert.match(wrapper, /verifyInstaller\(setup,/);
	assert.match(wrapper, /!linux && installer \?/);
	assert.match(wrapper, /buildDeb\(release, config.version\)/);
	assert.match(wrapper, /verifyFile\(join\(release, 'workbench'\)\)/);
    assert.match(wrapper, /verifyInputs\(\);/);
    assert.match(tauri.build.beforeBuildCommand, /release-guard\.mjs/);
});

test("desktop has just the main window, without agent commands, runtime resources or scheduler", () => {
	assert.deepEqual(tauri.app.windows.map(w => w.label), ["main"]);
	assert.deepEqual(tauri.bundle.targets, ["nsis"]);
	assert.equal(Object.keys(tauri.bundle.resources || {}).length, 0);
	assert.doesNotMatch(tauri.build?.beforeBuildCommand || "", /pi-runtime/);
	const readSource = (...paths) => fs.readFileSync(path.join(appRoot, "src-tauri", ...paths), "utf8");
	assert.doesNotMatch(readSource("build.rs"), /pin_release_runtime|WORKBENCH_PI_RUNTIME|prepare-pi-runtime/);
	const lib = readSource("src", "lib.rs");
	assert.doesNotMatch(lib, /pi::(?:manager|scheduler|stream)::|agents::scheduler::/);
	const handlers = lib.split("generate_handler![")[1].split("])")[0];
	assert.match(handlers, /::get_change_revision,/);
	assert.match(handlers, /::restore_full_backup,/);
	assert.doesNotMatch(handlers, /::pi_\w+,|::\w*agent\w*,|::\w*(?:chat|dispatch|session)\w*,/);
	assert.doesNotMatch(lib, /get_webview_window\("chat"\)/);
});

test("production startup and release checks ignore any stale local SDK", () => {
	for (const key of ["build", "build:daily", "build:review", "test:build-consistency"]) {
		assert.doesNotMatch(pkg.scripts[key], /legacy-runtime|prepare-pi-runtime|prepare-tamper/);
	}
	const commands = fs.readFileSync(path.join(appRoot, "src-tauri/src/commands.rs"), "utf8");
	const body = name => {
		const start = commands.indexOf("fn " + name + "(");
		assert.ok(start >= 0, "missing command helper " + name);
		return commands.slice(start, commands.indexOf("\n}", start));
	};
	const change = body("change_todo_status");
	assert.match(change, /todos::transition_checked\(/);
	assert.doesNotMatch(commands, /fn toggle_todo\(/);
	for (const command of ["complete_todo", "set_todo_status"]) {
		const handler = body(command);
		assert.match(handler, /expected:\s*model::Todo/);
		assert.match(handler, /change_todo_status\(/);
		assert.doesNotMatch(change + handler, /apply_board_hook|dispatch_task|assign_agent|cancel_tasks_for_todo/);
	}
});

test("review package contains only the pinned Node launcher and license, no SDK", () => {
	const pack = fs.readFileSync(path.join(appRoot, "scripts", "desktop-pack.mjs"), "utf8");
	assert.match(pack, /'node\.exe': 'ae1a50511be58e987483fdbc12125407443926d2d394669ade2352776e920dd3'/);
	assert.match(pack, /'LICENSE': '8cc9bb466b19fc7e7cc99d03e9df1132021fda8b01eea2624c58bb372dbef576'/);
	assert.match(pack, /assert\.equal\(hash, expected, name\)/);
	assert.match(pack, /'app\/launcher\/' \+ name, expected/);
	assert.doesNotMatch(pack, /app\/pi-runtime\/|sdk\/src\/|RUNTIME_MANIFEST\.json/);
});
