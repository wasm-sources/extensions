const encoder = new TextEncoder();
const sha = async (value: string) =>
	new Uint8Array(await crypto.subtle.digest("SHA-256", encoder.encode(value)));

async function readerCrypto(
	input: { query: string; ts: number } | { payload: string },
) {
	const key = await crypto.subtle.importKey(
		"raw",
		Uint8Array.from(atob("51Xq4C5Od/ciaHS+NT0/8KF31ka7OiASWPt4fdUUtk4="), (c) =>
			c.charCodeAt(0),
		),
		"AES-GCM",
		false,
		["encrypt", "decrypt"],
	);
	if ("payload" in input) {
		const bytes = Uint8Array.from(atob(input.payload), (c) => c.charCodeAt(0));
		const clear = await crypto.subtle.decrypt(
			{ name: "AES-GCM", iv: bytes.slice(1, 13) },
			key,
			bytes.slice(13),
		);
		return JSON.parse(new TextDecoder().decode(clear));
	}
	const { query, ts } = input;
	const qh = Array.from(await sha(query), (b) =>
		b.toString(16).padStart(2, "0"),
	).join("");
	const iv = (await sha(`5:194:${qh}:${ts}:k9`)).slice(0, 12);
	const signature = JSON.stringify({
		v: 1,
		ts,
		epoch: 5,
		buildId: "194",
		qh,
		k: "k9",
	});
	const encrypted = await crypto.subtle.encrypt(
		{ name: "AES-GCM", iv },
		key,
		encoder.encode(signature),
	);
	return btoa(String.fromCharCode(1, ...iv, ...new Uint8Array(encrypted)));
}
Object.assign(globalThis, { readerCrypto });
