import assert from "node:assert/strict";
import { after, test } from "node:test";
import { cp, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { BrokerClient, type Access, type Account, type Directory } from "./authbaton/client.ts";

// Exercise the installed pi runtime with isolated metadata and an in-memory
// credential store. No installed extension/config, real socket, or model is used.
const piRoot = join(execFileSync("npm", ["root", "-g"], { encoding: "utf8" }).trim(), "@earendil-works/pi-coding-agent");
const aiRoot = `${piRoot}/node_modules/@earendil-works/pi-ai/dist`;
const root = await mkdtemp(join(tmpdir(), "authmanager-pi-provider-test-"));
after(async () => { await rm(root, { recursive: true, force: true }); });
for (const file of ["index.ts", "client.ts", "session.ts", "names.ts", "web-run.ts", "image-gen.ts"]) {
	await cp(new URL(`./authbaton/${file}`, import.meta.url), join(root, file));
}
await writeFile(join(root, "bindings.json"), "{}\n");
const { createJiti } = await import(`${piRoot}/node_modules/jiti/lib/jiti.mjs`);
const jiti = createJiti(import.meta.url, { fsCache: false, alias: {
	"@earendil-works/pi-ai/providers/all": `${aiRoot}/providers/all.js`,
	"@earendil-works/pi-coding-agent": `${piRoot}/dist/index.js`,
	"@earendil-works/pi-ai": `${aiRoot}/index.js`,
	"@earendil-works/pi-tui": `${piRoot}/node_modules/@earendil-works/pi-tui/dist/index.js`,
	typebox: `${piRoot}/node_modules/typebox/build/index.mjs`,
} });
const { registerAuthBaton } = await jiti.import(join(root, "index.ts")) as any;
const { ProviderNames } = await jiti.import(join(root, "names.ts")) as any;
const { ModelRuntime } = await import(`${piRoot}/dist/core/model-runtime.js`);
const { ModelConfig } = await import(`${piRoot}/dist/core/model-config.js`);
const { RuntimeCredentials } = await import(`${piRoot}/dist/core/runtime-credentials.js`);
const { InMemoryCodingAgentModelsStore } = await import(`${piRoot}/dist/core/models-store.js`);
const { InMemoryCredentialStore } = await import(`${aiRoot}/auth/credential-store.js`);
const { refreshModelCatalogs } = await import(`${piRoot}/dist/modes/interactive/model-catalog-refresh.js`);

const DEFAULT = "authbaton-codex";
const A = "00000000-0000-4000-8000-000000000001";
const B = "00000000-0000-4000-8000-000000000002";
const C = "00000000-0000-4000-8000-000000000003";
const readable = new Map([[A, `${DEFAULT}-nova`], [B, `${DEFAULT}-orbit`], [C, `${DEFAULT}-lab-team`]]);
const account = (id: string, label: string, current = false): Account => ({ id, label, current, state: "delegated", automatic: true });

class SyntheticBroker extends BrokerClient {
	directory: Directory = { accounts: [account(A, "Nova", true), account(B, "orbit"), account(C, "lab team")], recovery_needed: false };
	offline = false;
	failNextDirectory = false;
	directoryCalls = 0;
	latencyMs = 0;
	accessCalls: string[] = [];
	generation = 1;
	constructor() { super(join(root, "never-connected.sock")); }
	async accounts(signal?: AbortSignal): Promise<Directory> {
		signal?.throwIfAborted();
		this.directoryCalls++;
		if (this.latencyMs) await new Promise((resolve) => setTimeout(resolve, this.latencyMs));
		if (this.offline || this.failNextDirectory) {
			this.failNextDirectory = false;
			throw new Error("无法连接 AuthBaton（合成服务离线）");
		}
		return structuredClone(this.directory);
	}
	async access(id: string, signal?: AbortSignal): Promise<Access> {
		signal?.throwIfAborted();
		this.accessCalls.push(id);
		if (this.offline) throw new Error("无法连接 AuthBaton（合成服务离线）");
		const selected = this.directory.accounts.find((entry) => entry.id === id);
		assert.ok(selected, "the extension must request an existing, explicit account");
		return { state: "ready", account_id: id, label: selected.label,
			access_token: `SYNTHETIC-${id}-${this.generation}`, expires_at: Math.floor(Date.now() / 1000) + 3600 };
	}
	select(id?: string): void {
		for (const entry of this.directory.accounts) entry.current = entry.id === id;
	}
}

type Handler = (...args: any[]) => unknown;
let fixtureId = 0;
async function fixture(client = new SyntheticBroker(), namesDirectory = join(root, `names-${fixtureId++}`)): Promise<any> {
	// The real constructor is used instead of create(), so no builtin ambient
	// auth checks, auth.json, models.json, or remote catalog can be consulted.
	const runtime = new ModelRuntime(new RuntimeCredentials(new InMemoryCredentialStore()),
		await ModelConfig.load(undefined), undefined, new InMemoryCodingAgentModelsStore(), [], false);
	const events = new Map<string, Handler[]>();
	const tools = new Map<string, any>();
	let active: string[] = ["read"];
	const activeChanges: string[][] = [];
	const commands = new Map<string, { handler: Handler }>();
	const notices: { message: string; type: string }[] = [];
	const context = { ui: { setStatus(): void {}, notify(message: string, type: string): void { notices.push({ message, type }); } } };
	const refresh = async (): Promise<void> => {
		const result = await refreshModelCatalogs(runtime, new AbortController().signal);
		assert.equal(result.aborted, false);
		assert.equal(result.errors.size, 0);
		assert.equal(runtime.getError(), undefined);
	};
	await registerAuthBaton({
		registerProvider: (provider: any): void => runtime.registerNativeProvider(provider),
		unregisterProvider: (id: string): void => runtime.unregisterProvider(id),
		on: (event: string, handler: Handler): void => { events.set(event, [...(events.get(event) ?? []), handler]); },
		registerTool: (tool: any): void => { tools.set(tool.name, tool); },
		getActiveTools: (): string[] => [...active],
		setActiveTools: (names: string[]): void => { active = [...names]; activeChanges.push(active); },
		registerCommand: (name: string, command: { handler: Handler }): void => { commands.set(name, command); },
	}, client, new ProviderNames(namesDirectory));
	await refresh();
	return {
		client, runtime, notices, namesDirectory, refresh, tools, activeChanges,
		active: (): string[] => active,
		modelCount: runtime.getModels(DEFAULT).length,
		available: (id: string): number => runtime.getAvailableSnapshot().filter((model: any) => model.provider === id).length,
		emit: async (event: string, payload = {}, extra = {}): Promise<void> => { for (const handler of events.get(event)!) await handler(payload, { ...context, ...extra }); },
		update: async (): Promise<void> => { await commands.get("authbaton")!.handler("", context); await refresh(); },
	};
}

test("default remains listed through failed directory probes without resolving credentials", async () => {
	const f = await fixture();
	assert.ok(f.modelCount > 0);
	assert.equal(f.available(DEFAULT), f.modelCount);
	const before = f.client.directoryCalls;
	assert.equal((await f.runtime.checkAuth(DEFAULT)).source, "AuthBaton（请求时连接）");
	assert.equal(f.client.directoryCalls, before, "default availability must not probe the broker");
	f.client.failNextDirectory = true;
	await f.refresh();
	assert.equal(f.available(DEFAULT), f.modelCount);
	f.client.offline = true;
	await f.refresh();
	assert.equal(f.available(DEFAULT), f.modelCount);
	assert.equal(f.runtime.getAvailableSnapshot().length, f.modelCount);
	assert.deepEqual(f.client.accessCalls, []);
	assert.equal(f.runtime.getProvider(DEFAULT).auth.oauth, undefined);
});

test("overlapping availability checks share one broker directory request", async () => {
	const f = await fixture();
	f.client.latencyMs = 20;
	const names = [...readable.values()];
	const before = f.client.directoryCalls;
	const checks = await Promise.all(Array.from({ length: 24 }, (_, i) => f.runtime.checkAuth(names[i % names.length])));
	assert.ok(checks.every((result: any) => result?.source === "AuthBaton"));
	assert.equal(f.client.directoryCalls - before, 1);
	f.client.offline = true;
	await f.refresh();
	assert.equal(f.runtime.getAvailableSnapshot().length, f.modelCount, "a settled request is not reused");
});

test("default resolution rejects offline, missing current and recovery without taking another account", async () => {
	const f = await fixture();
	f.client.offline = true;
	await assert.rejects(f.runtime.getAuth(DEFAULT), /无法连接 AuthBaton/);
	f.client.offline = false;
	f.client.select();
	await assert.rejects(f.runtime.getAuth(DEFAULT), /选择唯一/);
	f.client.select(A);
	f.client.directory.recovery_needed = true;
	await assert.rejects(f.runtime.getAuth(DEFAULT), /恢复未完成/);
	assert.deepEqual(f.client.accessCalls, []);
	await f.refresh();
	assert.equal(f.available(DEFAULT), f.modelCount);
});

test("readable providers and hidden UUID aliases resolve the same identities after rename and reload", async () => {
	const f = await fixture();
	const assertBindings = async (current: any): Promise<void> => {
		assert.deepEqual(new Set(current.runtime.getAvailableSnapshot().map((model: any) => model.provider)), new Set([DEFAULT, ...readable.values()]));
		for (const [id, name] of readable) {
			const old = `${DEFAULT}-${id}`;
			assert.equal(current.available(name), current.modelCount);
			assert.equal(current.available(old), 0);
			const restored = current.runtime.getModels(old)[0];
			assert.ok(restored);
			assert.equal(current.runtime.getModel(old, restored.id), restored);
			assert.equal(current.runtime.hasConfiguredAuth(old), true);
			const namedAuth = await current.runtime.getAuth(name);
			const oldAuth = await current.runtime.getAuth(restored);
			assert.equal(namedAuth.auth.apiKey, `SYNTHETIC-${id}-1`);
			assert.equal(oldAuth.auth.apiKey, namedAuth.auth.apiKey);
		}
	};
	await assertBindings(f);
	for (const entry of f.client.directory.accounts) entry.label = `Renamed ${entry.id}`;
	await f.update();
	await assertBindings(f);
	const reloaded = await fixture(f.client, f.namesDirectory);
	await assertBindings(reloaded);
	assert.deepEqual(f.client.accessCalls, [A, A, B, B, C, C, A, A, B, B, C, C, A, A, B, B, C, C]);
});

test("offline startup reconnects through the command and session event while preserving the default entry", async () => {
	const client = new SyntheticBroker();
	client.offline = true;
	const f = await fixture(client);
	assert.equal(f.runtime.getAvailableSnapshot().length, f.modelCount);
	assert.equal(f.available(DEFAULT), f.modelCount);
	await assert.rejects(f.runtime.getAuth(DEFAULT), /无法连接 AuthBaton/);
	client.offline = false;
	client.select(B);
	await f.update();
	assert.equal(f.notices.at(-1).type, "info");
	assert.equal(f.runtime.getAvailableSnapshot().length, f.modelCount * 4);
	assert.equal((await f.runtime.getAuth(DEFAULT)).auth.apiKey, `SYNTHETIC-${B}-1`);
	client.offline = true;
	await f.emit("session_start");
	await f.refresh();
	assert.equal(f.available(DEFAULT), f.modelCount);
	client.offline = false;
	client.select(C);
	await f.emit("session_start");
	await f.refresh();
	assert.equal(f.runtime.getAvailableSnapshot().length, f.modelCount * 4);
	assert.equal((await f.runtime.getAuth(DEFAULT)).auth.apiKey, `SYNTHETIC-${C}-1`);
	assert.deepEqual(client.accessCalls, [B, C]);
});

test("default account stays pinned during a run and follows the user's switch only after settlement", async () => {
	const f = await fixture();
	await f.emit("before_agent_start");
	assert.equal((await f.runtime.getAuth(DEFAULT)).auth.apiKey, `SYNTHETIC-${A}-1`);
	f.client.select(B);
	f.client.generation = 2;
	await f.update();
	assert.equal((await f.runtime.getAuth(DEFAULT)).auth.apiKey, `SYNTHETIC-${A}-2`);
	assert.equal((await f.runtime.getAuth(`${DEFAULT}-${A}`)).auth.apiKey, `SYNTHETIC-${A}-2`);
	await assert.rejects(f.runtime.getAuth(readable.get(B)), /固定账号/);
	assert.deepEqual(f.client.accessCalls, [A, A, A]);
	await f.emit("agent_settled");
	await f.emit("before_agent_start");
	assert.equal((await f.runtime.getAuth(DEFAULT)).auth.apiKey, `SYNTHETIC-${B}-2`);
	await f.emit("session_shutdown");
	f.client.select(C);
	await f.emit("before_agent_start");
	assert.equal((await f.runtime.getAuth(DEFAULT)).auth.apiKey, `SYNTHETIC-${C}-2`);
	assert.deepEqual(f.client.accessCalls, [A, A, A, B, C]);
});

test("web_run and image_gen are active only while an AuthBaton model is selected", async () => {
	const f = await fixture();
	assert.equal(f.tools.get("web_run").defaultActive, false);
	assert.equal(f.tools.get("image_gen").defaultActive, false);
	await f.emit("session_start", {}, { model: { provider: DEFAULT } });
	assert.deepEqual(f.active(), ["read", "web_run", "image_gen"]);
	await f.emit("model_select", { model: { provider: readable.get(B) } });
	await f.emit("model_select", { model: { provider: "openai-codex" } });
	assert.deepEqual(f.active(), ["read"]);
	await f.emit("session_start", {}, { model: undefined });
	assert.deepEqual(f.activeChanges, [["read", "web_run", "image_gen"], ["read"]], "unchanged selections leave pi's tools alone");
});

test("web_run posts the commands to Codex's standalone search with the model's own account", async (t) => {
	const f = await fixture();
	const claims = { "https://api.openai.com/auth": { chatgpt_account_id: "workspace", chatgpt_user_id: "user" } };
	const jwt = (id: string): string => `e30.${Buffer.from(JSON.stringify({ ...claims, sub: id })).toString("base64url")}.synthetic`;
	f.client.access = async (id: string) => { f.client.accessCalls.push(id); return { state: "ready", account_id: id, label: id, access_token: jwt(id), expires_at: 0 }; };
	const requests: { url: string; init: any }[] = [];
	let reply = (): Response => Response.json({ encrypted_output: "x", output: "Result text citeturn0search0", results: [{ type: "text_result", ref_id: "turn0search0", title: "Title", url: "https://example.test/a", snippet: "s" }, { type: "text_result", ref_id: "turn0view0", title: "Internal Error" }] });
	t.mock.method(globalThis, "fetch", async (url: string, init: any) => { requests.push({ url, init }); return reply(); });
	const text = (role: string, value: string, extra: object[] = []): object => ({ type: "message", message: { role, content: role === "user" ? value : [{ type: "text", text: value }, ...extra] } });
	const branch = [text("user", "q0"), text("assistant", "a0"), text("user", "q1"), { type: "custom" }, text("assistant", "a1", [{ type: "toolCall" }]), text("user", "q2")];
	const ctx = (provider: string) => ({ model: { provider, id: "gpt-6.1-sol" }, sessionManager: { getSessionId: () => "session-1", getBranch: () => branch } });
	const params = { search_query: [{ q: "DeepSeek news" }], open: [{ ref_id: "turn0search0" }] };
	const result = await f.tools.get("web_run").execute("call-1", params, undefined, undefined, ctx(readable.get(B)!));
	assert.deepEqual(result, { content: [{ type: "text", text: "Result text citeturn0search0" }], details: { results: [{ title: "Title", url: "https://example.test/a" }] } });
	assert.equal(requests[0].url, "https://chatgpt.com/backend-api/codex/alpha/search");
	assert.deepEqual(requests[0].init.headers, { authorization: `Bearer ${jwt(B)}`, "chatgpt-account-id": "workspace", originator: "pi", "content-type": "application/json" });
	assert.deepEqual(JSON.parse(requests[0].init.body), {
		id: "session-1", model: "gpt-6.1-sol", commands: params, max_output_tokens: 10000,
		settings: { allowed_callers: ["direct"], external_web_access: true },
		input: [
			{ type: "message", role: "user", content: [{ type: "input_text", text: "q1" }] },
			{ type: "message", role: "assistant", content: [{ type: "output_text", text: "a1" }] },
			{ type: "message", role: "user", content: [{ type: "input_text", text: "q2" }] },
		],
	});
	await f.tools.get("web_run").execute("call-2", params, undefined, undefined, ctx(DEFAULT));
	assert.deepEqual(f.client.accessCalls, [B, A], "the default provider searches with AuthBaton's current account");
	await assert.rejects(f.tools.get("web_run").execute("call-3", params, undefined, undefined, ctx("openai-codex")), /only works with AuthBaton/);
	reply = () => new Response("rate limited", { status: 429 });
	await assert.rejects(f.tools.get("web_run").execute("call-4", params, undefined, undefined, ctx(DEFAULT)), /HTTP 429 rate limited/);
	assert.equal(requests.length, 3);
});

test("web_run draws its commands and a short result like pi's own tools", async () => {
	const f = await fixture();
	const tool = f.tools.get("web_run");
	const theme = { fg: (_color: string, text: string) => text, bold: (text: string) => text };
	const draw = (component: any): string => component.render(120).map((line: string) => line.trimEnd()).join("\n").trim();
	assert.equal(draw(tool.renderCall({ search_query: [{ q: "a" }, { q: "b" }], open: [{ ref_id: "turn0search0" }], response_length: "short" }, theme, {})),
		"web_run a · b · open turn0search0");
	const result = { content: [{ type: "text", text: "..." }], details: { results: [{ title: "One", url: "https://example.test/1" }, { title: "Two", url: "https://example.test/2" }] } };
	assert.equal(draw(tool.renderResult(result, { expanded: false, isPartial: false }, theme, { isError: false })), "2 results");
	assert.equal(draw(tool.renderResult(result, { expanded: true, isPartial: false }, theme, { isError: false })), "One https://example.test/1\nTwo https://example.test/2");
	assert.equal(draw(tool.renderResult({ content: [{ type: "text", text: "web_run failed: HTTP 429" }] }, { expanded: false, isPartial: false }, theme, { isError: true })), "web_run failed: HTTP 429");
	// Weather, time and failed opens list no result with a URL; their text is shown without citation marks.
	const weather = { content: [{ type: "text", text: "\ue200cite\ue202turn0forecast0\ue201 Weather for Shanghai:\nCurrent Conditions: Cloudy" }], details: { results: [] } };
	assert.equal(draw(tool.renderResult(weather, { expanded: false, isPartial: false }, theme, { isError: false })), "Weather for Shanghai:");
	assert.equal(draw(tool.renderResult(weather, { expanded: true, isPartial: false }, theme, { isError: false })), "Weather for Shanghai:\nCurrent Conditions: Cloudy");
});

test("Grok uses Pi's xAI models, pins one account per run and never enables Codex tools", async () => {
	const client = new SyntheticBroker();
	const first = "grok-" + "a".repeat(64), second = "grok-" + "b".repeat(64);
	const group = { accounts: [account(first, "Atlas", true), account(second, "Birch")], recovery_needed: false };
	client.directory.grok = group;
	const seen: string[] = [];
	const codex = client.access.bind(client);
	client.access = async (id, signal, method = "access") => {
		if (method !== "grok.access") return codex(id, signal);
		assert.ok(group.accounts.some(a => a.id === id));
		seen.push(id);
		return { state: "ready", account_id: id, label: "Test", access_token: `TEST-${id}-${seen.length}`, expires_at: 2000000000 };
	};
	const f = await fixture(client);
	const d = "authbaton-grok";
	assert.ok(f.runtime.getModels(d).length > 0);
	assert.ok(f.runtime.getModels(d).every((m: any) => m.baseUrl === "https://api.x.ai/v1"));
	assert.equal(f.available(d), f.runtime.getModels(d).length);
	assert.equal(f.available(d + "-atlas"), f.available(d));
	assert.deepEqual(seen, [], "listing and checking does not lease access");
	await f.emit("model_select", { model: { provider: DEFAULT } });
	assert.ok(f.active().includes("web_run"));
	await f.emit("model_select", { model: { provider: d } });
	assert.deepEqual(f.active(), ["read"]);
	await f.emit("before_agent_start");
	assert.equal((await f.runtime.getAuth(d)).auth.apiKey, `TEST-${first}-1`);
	group.accounts[0].current = false;
	group.accounts[1].current = true;
	assert.equal((await f.runtime.getAuth(d)).auth.apiKey, `TEST-${first}-2`);
	await f.emit("agent_settled");
	assert.equal((await f.runtime.getAuth(d)).auth.apiKey, `TEST-${second}-3`);
	group.recovery_needed = true;
	await assert.rejects(f.runtime.getAuth(d), /恢复/);
	assert.deepEqual(client.accessCalls, []);
});
test("old Codex provider ids remain hidden and bound to their original accounts", async () => {
	const f = await fixture();
	for (const id of ["authmanager-codex", "authmanager-codex-nova", `authmanager-codex-${A}`]) {
		assert.equal(f.available(id), 0);
		assert.equal((await f.runtime.getAuth(f.runtime.getModels(id)[0])).auth.apiKey, `SYNTHETIC-${A}-1`);
	}
});

// A 1×1 PNG.
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

// pi's agent directory, where image_gen saves images, for one test.
function useAgentDir(t: any, dir: string): void {
	const previous = process.env.PI_CODING_AGENT_DIR;
	process.env.PI_CODING_AGENT_DIR = dir;
	t.after(() => { if (previous === undefined) delete process.env.PI_CODING_AGENT_DIR; else process.env.PI_CODING_AGENT_DIR = previous; });
}

function imageFixture(f: any, t: any, branch: object[] = []) {
	const claims = { "https://api.openai.com/auth": { chatgpt_account_id: "workspace", chatgpt_user_id: "user" } };
	const jwt = (id: string): string => `e30.${Buffer.from(JSON.stringify({ ...claims, sub: id })).toString("base64url")}.synthetic`;
	f.client.access = async (id: string) => { f.client.accessCalls.push(id); return { state: "ready", account_id: id, label: id, access_token: jwt(id), expires_at: 0 }; };
	const requests: { url: string; init: any }[] = [];
	const state = { reply: (): Response => Response.json({ created: 1, data: [{ b64_json: PNG }], size: "1536x1024" }) };
	t.mock.method(globalThis, "fetch", async (url: string, init: any) => { requests.push({ url, init }); return state.reply(); });
	const ctx = (provider: string) => ({ model: { provider, id: "gpt-6.2-sol" }, sessionManager: { getSessionId: () => "session/1", getBranch: () => branch } });
	return { jwt, requests, state, ctx, run: (params: object, provider = DEFAULT, id = "call_a|fc_1") => f.tools.get("image_gen").execute(id, params, undefined, undefined, ctx(provider)) };
}

test("image_gen makes an image with the model's own account and saves it in pi's agent directory", async (t) => {
	const f = await fixture();
	const agentDir = join(root, "agent-generate");
	useAgentDir(t, agentDir);
	const g = imageFixture(f, t);
	const result = await g.run({ prompt: "a red fox" }, readable.get(B)!);
	assert.equal(g.requests[0].url, "https://chatgpt.com/backend-api/codex/images/generations");
	assert.deepEqual(g.requests[0].init.headers, { authorization: `Bearer ${g.jwt(B)}`, "chatgpt-account-id": "workspace", originator: "pi", "content-type": "application/json" });
	assert.deepEqual(JSON.parse(g.requests[0].init.body), { prompt: "a red fox", background: "opaque", model: "gpt-image-2", quality: "auto", size: "auto" });
	// Codex's file name: the session and call ids with anything but letters, digits, - and _ replaced.
	const path = join(agentDir, "generated_images", "session_1", "call_a.png");
	assert.deepEqual(await readFile(path), Buffer.from(PNG, "base64"));
	assert.deepEqual(result.details, { path, width: 1536, height: 1024 });
	assert.deepEqual(result.content[0], { type: "image", data: PNG, mimeType: "image/png" });
	assert.equal(result.content[1].text, `Generated images are saved to ${dirname(path)} as ${path} by default.\nIf you need to use a generated image at another path, copy it and leave the original in place unless the user explicitly asks you to delete it.\nThe generated image is already displayed to the user. There is no need to render it in the final response as a Markdown image or file link.`);
	// Without a size in the response, the PNG header says it.
	g.state.reply = () => Response.json({ data: [{ b64_json: PNG }] });
	assert.deepEqual((await g.run({ prompt: "again" }, DEFAULT, "call_b")).details, { path: join(agentDir, "generated_images", "session_1", "call_b.png"), width: 1, height: 1 });
	assert.deepEqual(f.client.accessCalls, [B, A], "the default provider draws with AuthBaton's current account");
});

test("image_gen edits the images a call names by path or the conversation's latest ones", async (t) => {
	const f = await fixture();
	useAgentDir(t, join(root, "agent-edit"));
	const image = (data: string, mimeType = "image/png") => ({ type: "image", data, mimeType });
	const branch = [
		{ type: "message", message: { role: "user", content: [image("U1"), { type: "text", text: "two" }, image("U2", "image/jpeg")] } },
		{ type: "message", message: { role: "assistant", content: [image("ASSISTANT")] } },
		{ type: "custom" },
		{ type: "message", message: { role: "toolResult", content: [image("T1"), { type: "text", text: "saved" }] } },
		{ type: "message", message: { role: "user", content: "text only" } },
	];
	const g = imageFixture(f, t, branch);
	const file = join(root, "input.png");
	await writeFile(file, Buffer.from(PNG, "base64"));
	await g.run({ prompt: "make it blue", referenced_image_paths: [file], transparent_background: true });
	assert.equal(g.requests[0].url, "https://chatgpt.com/backend-api/codex/images/edits");
	assert.deepEqual(JSON.parse(g.requests[0].init.body), { prompt: "make it blue", background: "transparent", model: "gpt-image-2", quality: "auto", size: "auto", images: [{ image_url: `data:image/png;base64,${PNG}` }] });
	// Codex counts the user's and the tools' images, newest last, and sends them oldest first.
	await g.run({ prompt: "merge", num_last_images_to_include: 2 });
	assert.deepEqual(JSON.parse(g.requests[1].init.body).images, [{ image_url: "data:image/jpeg;base64,U2" }, { image_url: "data:image/png;base64,T1" }]);
	await g.run({ prompt: "all", num_last_images_to_include: 3 });
	assert.deepEqual(JSON.parse(g.requests[2].init.body).images.map((i: any) => i.image_url.split(",")[1]), ["U1", "U2", "T1"]);
	await assert.rejects(g.run({ prompt: "x", num_last_images_to_include: 4 }), /requested the last 4 conversation images, but only 3 were available/);
	await assert.rejects(g.run({ prompt: "x", referenced_image_paths: [file], num_last_images_to_include: 1 }), /provide only one of/);
	await assert.rejects(g.run({ prompt: "x", referenced_image_paths: ["input.png"] }), /must be absolute/);
	await assert.rejects(g.run({ prompt: "x", referenced_image_paths: [join(root, "missing.png")] }), /unable to read referenced image/);
	await writeFile(join(root, "notes.txt"), "not an image");
	await assert.rejects(g.run({ prompt: "x", referenced_image_paths: [join(root, "notes.txt")] }), /is not a PNG, JPEG or WebP image/);
	assert.equal(g.requests.length, 3, "a call that cannot name its images sends nothing");
	await assert.rejects(g.run({ prompt: "x" }, "openai-codex"), /only works with AuthBaton/);
	g.state.reply = () => new Response("rate limited", { status: 429 });
	await assert.rejects(g.run({ prompt: "x" }), /image_gen failed: HTTP 429 rate limited/);
	g.state.reply = () => Response.json({ data: [] });
	await assert.rejects(g.run({ prompt: "x" }), /image_gen returned no image data/);
});

test("image_gen draws its prompt and where the image was saved", async () => {
	const f = await fixture();
	const tool = f.tools.get("image_gen");
	const theme = { fg: (_color: string, text: string) => text, bold: (text: string) => text };
	const draw = (component: any): string => component.render(160).map((line: string) => line.trimEnd()).join("\n").trim();
	assert.equal(draw(tool.renderCall({ prompt: "a red fox\nin snow" }, theme, {})), "image_gen a red fox");
	assert.equal(draw(tool.renderCall({ prompt: "x".repeat(100), num_last_images_to_include: 2 }, theme, {})), `image_gen ${"x".repeat(79)}… · edits 2 images`);
	const result = { content: [{ type: "image", data: PNG, mimeType: "image/png" }, { type: "text", text: "..." }], details: { path: "/tmp/a.png", width: 1536, height: 1024 } };
	assert.equal(draw(tool.renderResult(result, { expanded: false, isPartial: false }, theme, { isError: false })), "/tmp/a.png · 1536×1024");
	assert.equal(draw(tool.renderResult(result, { expanded: false, isPartial: true }, theme, { isError: false })), "Generating image...");
	assert.equal(draw(tool.renderResult({ content: [{ type: "text", text: "image_gen failed: HTTP 429" }] }, { expanded: false, isPartial: false }, theme, { isError: true })), "image_gen failed: HTTP 429");
});
