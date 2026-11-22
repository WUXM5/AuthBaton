import type { ExtensionAPI, SessionEntry } from "@earendil-works/pi-coding-agent";
import { getAgentDir } from "@earendil-works/pi-coding-agent";
import { Text } from "@earendil-works/pi-tui";
import { Type, type Static } from "typebox";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { dirname, isAbsolute, join } from "node:path";

// Codex's image generation for ChatGPT accounts: a client-run `image_gen` that posts the prompt, and
// the images to edit, to the Codex backend's images API, saves the PNG under
// `generated_images/<session>/<call>.png` in pi's agent directory, and gives the model the image
// with where it is. Which image model and quality is the backend's choice: it answered alike
// whatever `model` and `quality` were sent (2026-10-18).
//
// The tool description and argument schema are adapted from OpenAI Codex rust-v0.163.0
// (codex-rs/ext/image-generation), Copyright 2025 OpenAI, licensed under the Apache License,
// Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Changed: the tool is named `image_gen`
// instead of `image_gen.imagegen`, without the code mode guidance; `read` looks at a local image
// instead of `view_image`, and shell commands or scripts stand in for the `python` tool.

const NAME = "image_gen";
/** What Codex sends (codex-rs/ext/image-generation/src/tool.rs `IMAGE_MODEL`). */
const MODEL = "gpt-image-2";
const MAX_IMAGES = 5;

const DESCRIPTION = `The \`${NAME}\` tool enables image generation from descriptions and editing of existing images based on specific instructions. Use it when:

- The user requests an image based on a scene description, such as a diagram, portrait, comic, meme, or any other visual.
- The user wants to modify an attached or previously generated image with specific changes, including adding or removing elements, altering colors, improving quality/resolution, or transforming the style (e.g., cartoon, oil painting).

Guidelines:
- ${NAME} can take a minute or more to finish.
- Set \`transparent_background\` to true when the request calls for a transparent background, including background removal or a cutout; set it to false otherwise. For edits, preserve existing transparency unless the user asks to change it.
- Omit both \`referenced_image_paths\` and \`num_last_images_to_include\` when generating a brand new image.
- For edits, use \`referenced_image_paths\` when every target image has a local file path.
- If you have not seen a local image yet, use \`read\` to inspect it before editing.
- Use \`num_last_images_to_include\` only when at least one target image has no local file path.
- Set \`num_last_images_to_include\` to the smallest number of recent conversation images that includes every target image, up to 5.
- Never provide both \`referenced_image_paths\` and \`num_last_images_to_include\`.
- If neither mechanism can include every target image, ask the user to attach the missing images again.
- Directly generate the image without reconfirmation or clarification unless required images must be attached again.
- Always use this tool for image editing unless the user explicitly requests otherwise. Do not edit images with shell commands or scripts unless specifically instructed.
`;

const parameters = Type.Object({
	prompt: Type.String(),
	transparent_background: Type.Optional(Type.Boolean({ description: "Whether the output should have a transparent background. Defaults to false." })),
	referenced_image_paths: Type.Optional(Type.Array(Type.String(), { maxItems: MAX_IMAGES })),
	num_last_images_to_include: Type.Optional(Type.Integer({ minimum: 1, maximum: MAX_IMAGES })),
});

type Image = { data: string; mimeType: string };
type Details = { path: string; width?: number; height?: number };

/** PNG, JPEG or WebP, by the first bytes: what the images API takes. */
function imageType(bytes: Buffer): string | undefined {
	if (bytes.subarray(0, 8).equals(Buffer.from("\x89PNG\r\n\x1a\n", "latin1"))) return "image/png";
	if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return "image/jpeg";
	if (bytes.toString("latin1", 0, 4) === "RIFF" && bytes.toString("latin1", 8, 12) === "WEBP") return "image/webp";
	return undefined;
}

/**
 * The last `count` images of the conversation, oldest first: the user's and those tools returned (a
 * generated image is in its call's result), newest first within a message, as Codex counts them.
 */
function recentImages(entries: SessionEntry[], count: number): Image[] {
	const images: Image[] = [];
	for (const entry of [...entries].reverse()) {
		if (entry.type !== "message" || (entry.message.role !== "user" && entry.message.role !== "toolResult")) continue;
		const content = entry.message.content as string | { type: string; data?: string; mimeType?: string }[];
		if (typeof content === "string") continue;
		for (const part of [...content].reverse()) {
			if (part.type === "image" && images.length < count) images.push({ data: part.data!, mimeType: part.mimeType! });
		}
	}
	if (images.length < count) throw new Error(`requested the last ${count} conversation images, but only ${images.length} were available`);
	return images.reverse();
}

/** The request a call makes: a new image, or an edit of the images it names (by path, or the conversation's latest). */
async function imageRequest(args: Static<typeof parameters>, entries: () => SessionEntry[]): Promise<{ path: "generations" | "edits"; body: object }> {
	const common = { prompt: args.prompt, background: args.transparent_background ? "transparent" : "opaque", model: MODEL, quality: "auto", size: "auto" };
	const paths = args.referenced_image_paths ?? [];
	if (paths.length > 0 && args.num_last_images_to_include !== undefined) {
		throw new Error("provide only one of `referenced_image_paths` or `num_last_images_to_include`");
	}
	if (paths.length === 0 && args.num_last_images_to_include === undefined) return { path: "generations", body: common };
	const images: Image[] = [];
	for (const path of paths) {
		if (!isAbsolute(path)) throw new Error(`referenced image path \`${path}\` must be absolute`);
		const bytes = await readFile(path).catch((error: Error) => { throw new Error(`unable to read referenced image at \`${path}\`: ${error.message}`); });
		const mimeType = imageType(bytes);
		if (!mimeType) throw new Error(`referenced image at \`${path}\` is not a PNG, JPEG or WebP image`);
		images.push({ data: bytes.toString("base64"), mimeType });
	}
	if (args.num_last_images_to_include !== undefined) images.push(...recentImages(entries(), args.num_last_images_to_include));
	return { path: "edits", body: { ...common, images: images.map(({ data, mimeType }) => ({ image_url: `data:${mimeType};base64,${data}` })) } };
}

/** Width and height: as the response says (`1536x1024`), else from the PNG's header. */
function dimensions(size: unknown, png: Buffer): { width?: number; height?: number } {
	const match = /^(\d+)x(\d+)$/.exec(String(size ?? ""));
	if (match) return { width: Number(match[1]), height: Number(match[2]) };
	return png.length >= 24 ? { width: png.readUInt32BE(16), height: png.readUInt32BE(20) } : {};
}

/** A file name from an id, as Codex makes one: letters, digits, `-` and `_` only. */
const fileName = (id: string): string => id.replace(/[^A-Za-z0-9_-]/g, "_") || "generated_image";

/** Where the image is, for the model (Codex's words). */
const outputHint = (path: string): string =>
	`Generated images are saved to ${dirname(path)} as ${path} by default.\nIf you need to use a generated image at another path, copy it and leave the original in place unless the user explicitly asks you to delete it.\nThe generated image is already displayed to the user. There is no need to render it in the final response as a Markdown image or file link.`;

/**
 * Registers `image_gen`, which works only while the model is one of `provides` (the AuthManager
 * providers); `token` gives the access token of that provider's account. Returns the tool's name.
 */
export function registerImageGen(pi: ExtensionAPI, baseUrl: string, provides: (provider: string) => boolean, token: (provider: string, signal?: AbortSignal) => Promise<string>): string {
	pi.registerTool({
		name: NAME,
		label: NAME,
		description: DESCRIPTION,
		parameters,
		defaultActive: false,
		async execute(toolCallId, params, signal, _onUpdate, ctx) {
			const model = ctx.model;
			if (!model || !provides(model.provider)) throw new Error(`${NAME} only works with AuthManager's Codex models`);
			const request = await imageRequest(params, () => ctx.sessionManager.getBranch());
			const access = await token(model.provider, signal);
			const claims = JSON.parse(Buffer.from(access.split(".")[1], "base64url").toString("utf8"));
			const response = await fetch(`${baseUrl}/codex/images/${request.path}`, {
				method: "POST",
				signal,
				headers: { authorization: `Bearer ${access}`, "chatgpt-account-id": claims["https://api.openai.com/auth"].chatgpt_account_id, originator: "pi", "content-type": "application/json" },
				body: JSON.stringify(request.body),
			});
			if (!response.ok) throw new Error(`${NAME} failed: HTTP ${response.status} ${(await response.text()).slice(0, 300)}`);
			const body = await response.json() as { data?: { b64_json?: string }[]; size?: string };
			const data = body.data?.[0]?.b64_json;
			if (!data) throw new Error(`${NAME} returned no image data`);
			const png = Buffer.from(data, "base64");
			const path = join(getAgentDir(), "generated_images", fileName(ctx.sessionManager.getSessionId()), `${fileName(toolCallId.split("|")[0])}.png`);
			await mkdir(dirname(path), { recursive: true });
			await writeFile(path, png);
			const details: Details = { path, ...dimensions(body.size, png) };
			return { content: [{ type: "image", data, mimeType: "image/png" }, { type: "text", text: outputHint(path) }], details };
		},
		renderCall(args, theme) {
			const prompt = String(args.prompt ?? "").split("\n")[0];
			const edits = (args.referenced_image_paths?.length ?? 0) + (args.num_last_images_to_include ?? 0);
			return new Text(`${theme.fg("toolTitle", theme.bold(NAME))} ${theme.fg("accent", prompt.length > 80 ? `${prompt.slice(0, 79)}…` : prompt)}${edits ? theme.fg("dim", ` · edits ${edits} image${edits === 1 ? "" : "s"}`) : ""}`, 0, 0);
		},
		// pi draws the image itself, under what this returns.
		renderResult(result, { isPartial }, theme, context) {
			if (isPartial) return new Text(theme.fg("dim", "Generating image..."), 0, 0);
			if (context.isError) return new Text(theme.fg("error", result.content.map((block) => block.type === "text" ? block.text : "").join("\n")), 0, 0);
			const { path, width, height } = result.details as Details;
			return new Text(theme.fg("dim", width && height ? `${path} · ${width}×${height}` : path), 0, 0);
		},
	});
	return NAME;
}
