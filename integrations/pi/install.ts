// Explicit, local-only migration. Credentials are never printed or sent to a network.
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { DatabaseSync } from "node:sqlite";
import { copyFile, mkdir, readFile, rename, writeFile, readdir, lstat, mkdtemp, cp } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { BrokerClient } from "./authbaton/client.ts";

const home = homedir();
const root = process.env.PI_CODING_AGENT_DIR || join(home, ".pi/agent");
const extension = join(root, "extensions/authbaton");
const legacy = join(root, "extensions/authmanager-codex");
const authPath = join(root, "auth.json");
const oldPath = join(root, "extensions/codex-accounts.ts");
const source = join(dirname(fileURLToPath(import.meta.url)), "authbaton");
const installing = process.argv.includes("--install");
async function installed(path: string): Promise<boolean> {
	const info = await lstat(path).catch(error => { if (error.code !== "ENOENT") throw error; });
	if (!info) return false;
	if (!info.isDirectory() || info.isSymbolicLink() || info.uid !== process.getuid?.()) throw new Error("插件目录异常，未修改");
	return true;
}
const previous = await installed(extension) ? extension : await installed(legacy) ? legacy : undefined;
if (previous === extension && await installed(legacy)) throw new Error("已有两份插件，请先核对账号关联");

async function install(bindings?: Record<string, string>, auth?: { original: Buffer; next: string }): Promise<void> {
	if (!installing) {
		console.log(JSON.stringify({ mode: "preview", target: "authbaton", upgrading: !!previous, migrateOAuth: !!auth }));
		return;
	}
	await mkdir(join(root, "extensions"), { recursive: true, mode: 0o700 });
	await mkdir(join(root, "backups"), { recursive: true, mode: 0o700 });
	const backup = await mkdtemp(join(root, "backups/authbaton-"));
	const staged = join(backup, "new");
	await mkdir(staged, { mode: 0o700 });
	const files = ["index.ts", "client.ts", "session.ts", "names.ts", "web-run.ts", "image-gen.ts"];
	// Preserve optional, locally installed tools and permanent ID bindings.
	// Do not modify Pi's auth.json or default model during a plugin upgrade.
	if (previous) {
		for (const file of await readdir(previous)) {
			if (files.includes(file) || (bindings && file === "bindings.json")) continue;
			await cp(join(previous, file), join(staged, file), { recursive: true, verbatimSymlinks: true });
		}
	}
	for (const file of files) await copyFile(join(source, file), join(staged, file));
	if (bindings) await writeFile(join(staged, "bindings.json"), `${JSON.stringify(bindings, null, 2)}\n`, { mode: 0o600 });
	if (auth) {
		await writeFile(join(backup, "auth.json"), auth.original, { mode: 0o600, flag: "wx" });
		await writeFile(join(backup, "auth.new"), auth.next, { mode: 0o600, flag: "wx" });
	}
	let moved = false, retired = false, activated = false;
	try {
		if (previous) { await rename(previous, join(backup, "previous")); moved = true; }
		if (auth) {
			try { await rename(oldPath, join(backup, "codex-accounts.ts")); retired = true; }
			catch (error) { if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error; }
		}
		await rename(staged, extension);
		activated = true;
		if (auth) await rename(join(backup, "auth.new"), authPath);
	} catch (error) {
		if (activated) await rename(extension, staged);
		if (retired) await rename(join(backup, "codex-accounts.ts"), oldPath);
		if (moved) await rename(join(backup, "previous"), previous!);
		throw error;
	}
	console.log(JSON.stringify({ installed: extension, backup, defaultModelUnchanged: true, migratedOAuth: !!auth }));
}

// The historic credential migration is an independent, explicit opt-in.
async function migrate(): Promise<void> {
	const legacyKeys = ["openai-codex-personal", "openai-codex-luma"];
	const globalModules = execFileSync("npm", ["root", "-g"], { encoding: "utf8" }).trim();
	const require = createRequire(join(globalModules, "@earendil-works/pi-coding-agent/package.json"));
	const lockfile = require("proper-lockfile");
	const directory = await new BrokerClient().accounts();
	const db = new DatabaseSync(join(home, "Library/Application Support/AuthManager/accounts.sqlite3"), { readOnly: true });
	let managed: any[];
	try { managed = JSON.parse((db.prepare("SELECT body FROM state WHERE id=1").get() as { body: string }).body).accounts; }
	finally { db.close(); }
	let previousBindings: Record<string, string> = {};
	try { previousBindings = JSON.parse(await readFile(join(previous ?? extension, "bindings.json"), "utf8")); }
	catch (error) { if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw new Error("已有账号关联文件不可读，未迁移"); }

	const release = await lockfile.lock(authPath, { realpath: false, stale: 30_000, retries: { retries: 5, minTimeout: 100, maxTimeout: 500 } });
	try {
		const original = await readFile(authPath);
		const auth = JSON.parse(original.toString("utf8"));
		if (typeof auth !== "object" || auth === null || Array.isArray(auth)) throw new Error("pi 认证文件格式无效，未迁移");
		const bindings: Record<string, string> = { ...previousBindings };
		for (const key of legacyKeys) {
			const credential = auth[key];
			if (!credential) continue;
			if (credential.type !== "oauth" || typeof credential.access !== "string") throw new Error(`${key} 不是预期的 OAuth 配置，未迁移`);
			let claims: any;
			try { claims = JSON.parse(Buffer.from(credential.access.split(".")[1], "base64url").toString()); }
			catch { throw new Error(`${key} 身份无法读取，未迁移`); }
			const identity = claims["https://api.openai.com/auth"];
			if (!identity?.chatgpt_account_id || identity.chatgpt_account_id !== credential.accountId) throw new Error(`${key} 工作区身份不一致，未迁移`);
			const owner = `codex:${identity?.chatgpt_user_id ?? identity?.user_id}:${credential.accountId}`;
			const matches = managed.filter((a) => a.provider === "codex" && a.metadata?.owner === owner);
			if (matches.length !== 1 || !directory.accounts.some((a) => a.id === matches[0].id)) throw new Error(`${key} 未在 AuthManager 唯一登记，未迁移`);
			bindings[key] = matches[0].id;
		}
		if (Object.values(bindings).some((id) => !directory.accounts.some((a) => a.id === id))) throw new Error("关联账号已移除，未迁移");
		for (const key of legacyKeys) delete auth[key];
		await install(bindings, { original, next: `${JSON.stringify(auth, null, 2)}\n` });
	} finally { await release(); }
}
if (process.argv.includes("--migrate-legacy-oauth")) await migrate();
else await install();
