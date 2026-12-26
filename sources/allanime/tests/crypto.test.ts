import { expect, test } from "bun:test";
import { createCipheriv, createHash } from "node:crypto";
import { runInNewContext } from "node:vm";

const context = { crypto, TextEncoder, TextDecoder, atob, btoa };
const bundle = await Bun.file(
	new URL("../src/crypto.bundle", import.meta.url),
).text();
const reader = runInNewContext(`${bundle}\nglobalThis.readerCrypto`, context);
const key = Buffer.from(
	"e755eae02e4e77f7226874be353d3ff0a177d646bb3a201258fb787dd514b64e",
	"hex",
);
function seal(iv: Buffer, value: unknown) {
	const cipher = createCipheriv("aes-256-gcm", key, iv);
	return Buffer.concat([
		Buffer.from([1]),
		iv,
		cipher.update(JSON.stringify(value)),
		cipher.final(),
		cipher.getAuthTag(),
	]);
}
test("signs the exact GraphQL document", async () => {
	const query = await Bun.file(
		new URL("../src/pages.graphql", import.meta.url),
	).text();
	const ts = 1798305900000;
	const qh = createHash("sha256").update(query).digest("hex");
	const iv = createHash("sha256")
		.update(`5:194:${qh}:${ts}:k9`)
		.digest()
		.subarray(0, 12);
	const signed = seal(iv, { v: 1, ts, epoch: 5, buildId: "194", qh, k: "k9" });
	expect(await reader({ query, ts })).toBe(signed.toString("base64"));
});
test("authenticates encrypted chapter data", async () => {
	const pages = {
		chapterPages: { edges: [{ pictureUrls: [{ url: "1.jpg" }] }] },
	};
	const bytes = seal(Buffer.alloc(12, 4), pages);
	expect(await reader({ payload: bytes.toString("base64") })).toEqual(pages);
	bytes[bytes.length - 1] ^= 1;
	await expect(reader({ payload: bytes.toString("base64") })).rejects.toThrow();
});
