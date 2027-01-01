import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { ProviderNames } from "./authbaton/names.ts";

test("upgrade preserves custom tools, existing provider IDs and Pi's other credentials", () => {
	const root = mkdtempSync(join(tmpdir(), "authbaton-upgrade-"));
	const old = join(root, "extensions/authmanager-codex");
	const current = join(root, "extensions/authbaton");
	const install = (...args: string[]) => JSON.parse(execFileSync(process.execPath,
		[fileURLToPath(new URL("./install.ts", import.meta.url)), ...args],
		{ env: { ...process.env, PI_CODING_AGENT_DIR: root }, encoding: "utf8" }));
	try {
		mkdirSync(join(old, "provider-names"), { recursive: true });
		writeFileSync(join(old, "provider-names/authmanager-codex-first.json"), '"original"');
		writeFileSync(join(old, "index.ts"), "// old");
		writeFileSync(join(old, "bindings.json"), "{}");
		writeFileSync(join(old, "my-tool.ts"), "// optional");
		writeFileSync(join(root, "auth.json"), "fixture untouched");
		assert.equal(install().mode, "preview");
		assert.ok(!existsSync(current));
		const { backup } = install("--install");
		assert.equal(readFileSync(join(backup, "previous/index.ts"), "utf8"), "// old");
		assert.ok(!existsSync(old));
		install("--install");
		assert.equal(readFileSync(join(current, "my-tool.ts"), "utf8"), "// optional");
		assert.ok(existsSync(join(current, "image-gen.ts")));
		assert.equal(readFileSync(join(current, "bindings.json"), "utf8"), "{}");
		assert.equal(readFileSync(join(root, "auth.json"), "utf8"), "fixture untouched");
		const names = new ProviderNames(join(current, "provider-names"));
		const row = { id: "original", label: "renamed", current: true, state: "healthy", automatic: true };
		assert.equal(names.resolve([row]).get(row.id), "authbaton-codex-first");
		assert.equal(names.grok().resolve([row]).get(row.id), "authbaton-grok-renamed");
	} finally { rmSync(root, { recursive: true, force: true }); }
});
