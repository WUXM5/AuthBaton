import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { createProvider } from "@earendil-works/pi-ai";
import { builtinProviders } from "@earendil-works/pi-ai/providers/all";
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { BrokerClient, RunBinding, type Directory } from "./client.ts";
import { accountSession } from "./session.ts";
import { DEFAULT_PROVIDER as DEFAULT, GROK_PROVIDER, ProviderNames } from "./names.ts";
import { registerWebRun } from "./web-run.ts";

const blocked = new Set(["reauth", "attention", "unsaved", "uncertain", "pending"]);

export default async function register(pi: ExtensionAPI): Promise<void> {
	await registerAuthBaton(pi, new BrokerClient(), new ProviderNames(fileURLToPath(new URL("./provider-names", import.meta.url))));
}

export async function registerAuthBaton(pi: ExtensionAPI, client: BrokerClient, names = new ProviderNames()): Promise<void> {
	const codex = builtinProviders().find((provider) => provider.id === "openai-codex");
	if (!codex) throw new Error("AuthBaton 需要 pi 内置的 Codex provider");
	const binding = new RunBinding(client);
	const xai = builtinProviders().find((provider) => provider.id === "xai");
	const grok = new RunBinding(client, true);
	const grokNames = names.grok();
	const old = "authmanager-codex";
	// Provider id → its AuthBaton account (none: the current one).
	const registered = new Map<string, string | undefined>();
	const grokIDs = new Set<string>();
	// pi checks every provider together, and repeatedly. One broker connection per check
	// overflowed the socket's accept queue (ECONNREFUSED → "No API key found"), so checks
	// that overlap share the directory request already in flight.
	let pending: Promise<Directory> | undefined;
	const sharedDirectory = (): Promise<Directory> => pending ??= client.accounts().finally(() => { pending = undefined; });
	let legacy: Record<string, string> = {};
	try {
		const parsed: unknown = JSON.parse(readFileSync(fileURLToPath(new URL("./bindings.json", import.meta.url)), "utf8"));
		if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)
			|| !Object.entries(parsed).every(([key, value]) => /^openai-codex-(personal|luma)$/.test(key) && typeof value === "string" && /^[a-zA-Z0-9-]{1,80}$/.test(value))) throw new Error("invalid");
		legacy = parsed as Record<string, string>;
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw new Error("AuthBaton pi 账号关联配置无效");
	}
	const add = (id: string, name: string, accountId?: string, listed = true): void => {
		pi.registerProvider(createProvider({
			id, name, baseUrl: codex.baseUrl,
			auth: { apiKey: {
				name: "AuthBaton 管理的 Codex 订阅",
				async check({ signal }) {
					// The installed broker is configured even while its app is restarting.
					// Resolving a request still requires exactly one valid current identity.
					if (!accountId) return { source: "AuthBaton（请求时连接）", type: "api_key" as const };
					try {
						signal?.throwIfAborted();
						const directory = await sharedDirectory();
						const account = directory.accounts.find((a) => accountId ? a.id === accountId : a.current);
						return account && !directory.recovery_needed && !blocked.has(account.state) ? { source: "AuthBaton", type: "api_key" as const } : undefined;
					} catch { return undefined; }
				},
				async resolve({ signal }) {
					const access = await binding.access(accountId, signal);
					return { auth: { apiKey: access.access_token }, source: `AuthBaton · ${access.label}` };
				},
			} },
			models: codex.getModels().map((model) => ({ ...model, provider: id })),
			filterModels: listed ? undefined : () => [],
			api: {
				stream: (model, context, options) => codex.stream(model, context, accountSession(options)),
				streamSimple: (model, context, options) => codex.streamSimple(model, context, accountSession(options)),
			},
		}));
		registered.set(id, accountId);
	};
	const addGrok = (id: string, name: string, accountId?: string): void => {
		if (!xai) return;
		pi.registerProvider(createProvider({
			id, name, baseUrl: xai.baseUrl,
			auth: { apiKey: {
				name: "AuthBaton 管理的 Grok 订阅",
				async check({ signal }) {
					try {
						signal?.throwIfAborted();
						const directory = (await sharedDirectory()).grok;
						const row = directory?.accounts.find(a => accountId ? a.id === accountId : a.current);
						if (row && !directory?.recovery_needed && !blocked.has(row.state))
							return { source: "AuthBaton", type: "api_key" as const };
					} catch { /* Offline or unavailable, never fall back to an ambient key. */ }
					return undefined;
				},
				async resolve({ signal }) {
					const access = await grok.access(accountId, signal);
					return { auth: { apiKey: access.access_token }, source: `AuthBaton · Grok · ${access.label}` };
				},
			} },
			models: xai.getModels().map(model => ({ ...model, provider: id })),
			api: {
				stream: (model, context, options) => xai.stream({ ...model, baseUrl: xai.baseUrl }, context, options),
				streamSimple: (model, context, options) => xai.streamSimple({ ...model, baseUrl: xai.baseUrl }, context, options),
			},
		}));
		grokIDs.add(id);
	};
	const update = async (): Promise<Directory> => {
		const directory = await client.accounts();
		const displayIDs = names.resolve(directory.accounts, legacy);
		const wanted = new Set([DEFAULT, ...Object.keys(legacy), ...displayIDs.values(), ...directory.accounts.map((a) => `${DEFAULT}-${a.id}`)]);
		// Old Pi sessions can still reopen their saved providers. Hide aliases
		// from the picker and pin them to the same permanent account IDs.
		wanted.add(old);
		for (const id of [...wanted]) if (id.startsWith(DEFAULT + "-")) wanted.add(old + id.slice(DEFAULT.length));
		for (const id of registered.keys()) if (!wanted.has(id)) { pi.unregisterProvider(id); registered.delete(id); }
		for (const account of directory.accounts) {
			add(displayIDs.get(account.id)!, account.label, account.id);
			add(`${DEFAULT}-${account.id}`, account.label, account.id, false);
			add(old + displayIDs.get(account.id)!.slice(DEFAULT.length), account.label, account.id, false);
			add(`${old}-${account.id}`, account.label, account.id, false);
		}
		const rows = directory.grok?.accounts ?? [];
		const ids = grokNames.resolve(rows);
		for (const id of grokIDs) {
			if (id === GROK_PROVIDER || [...ids.values()].includes(id)) continue;
			pi.unregisterProvider(id);
			grokIDs.delete(id);
		}
		for (const row of rows) addGrok(ids.get(row.id)!, row.label, row.id);
		return directory;
	};
	add(DEFAULT, "Codex · 跟随 AuthBaton 当前账号");
	add(old, "Codex · AuthBaton", undefined, false);
	addGrok(GROK_PROVIDER, "Grok · 跟随 AuthBaton 当前账号");
	for (const [id, accountId] of Object.entries(legacy)) add(id, `Codex · ${id.endsWith("luma") ? "Luma" : "Personal"}（AuthBaton）`, accountId);
	// Offline startup must leave unrelated providers usable. Access requests fail explicitly.
	try { await update(); } catch { /* /authbaton reconnects without OAuth login. */ }
	const provides = (provider: string) => registered.has(provider);
	const token = async (provider: string, signal?: AbortSignal) => (await binding.access(registered.get(provider), signal)).access_token;
	registerWebRun(pi, codex.baseUrl, provides, token);
	// Retain the optional local Codex tool across a directory upgrade.
	const image = new URL("./image-gen.ts", import.meta.url);
	if (existsSync(fileURLToPath(image))) {
		const { registerImageGen } = await import(image.href);
		const tool = registerImageGen(pi, codex.baseUrl, provides, token);
		const follow = (provider?: string): void => {
			const active = pi.getActiveTools();
			const enabled = !!provider && provides(provider);
			if (active.includes(tool) !== enabled) pi.setActiveTools(enabled ? [...active, tool] : active.filter(name => name !== tool));
		};
		pi.on("session_start", (_event, ctx) => { follow(ctx.model?.provider); });
		pi.on("model_select", event => { follow(event.model.provider); });
	}
	pi.on("before_agent_start", () => { binding.begin(); grok.begin(); });
	pi.on("agent_settled", () => { binding.end(); grok.end(); });
	pi.on("session_shutdown", () => { binding.end(); grok.end(); });
	pi.on("session_start", async (_event, ctx) => {
		ctx.ui.setStatus("authbaton", undefined);
		try { await update(); } catch { /* Requests and /authbaton report connection errors. */ }
	});
	for (const command of ["authbaton", "authmanager"]) pi.registerCommand(command, {
		description: "更新 AuthBaton 账号列表；认证与续期在 AuthBaton 管理",
		handler: async (_args, ctx) => {
			try {
				const directory = await update();
				const current = directory.accounts.find((a) => a.current)?.label ?? "未选择";
				ctx.ui.notify(`已连接 AuthBaton，Codex ${directory.accounts.length} 个账号，当前 ${current}。Grok ${directory.grok?.accounts.length ?? 0} 个账号。可在 /model 跟随当前或指定账号。`, "info");
			} catch (error) { ctx.ui.notify(error instanceof Error ? error.message : "AuthBaton 未连接", "error"); }
		},
	});
}
