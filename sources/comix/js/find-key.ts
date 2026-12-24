type KeyHolder = { kid: string; material: () => ArrayLike<number> | null };

const scope = globalThis as unknown as Record<string, unknown>;

const isKeyHolder = (value: unknown): value is KeyHolder =>
  !!value &&
  typeof value === "object" &&
  typeof (value as KeyHolder).kid === "string" &&
  typeof (value as KeyHolder).material === "function";

const read = (holder: Record<string, unknown>, name: string): unknown => {
  try {
    return holder[name];
  } catch {
    return undefined;
  }
};

const keyOf = (value: unknown): string | null => {
  if (!isKeyHolder(value)) return null;
  const material = value.material();
  return material && material.length === 1088
    ? `${value.kid},${Array.from(material).join(",")}`
    : null;
};

const findKey = (): string | null => {
  const holders = scope.__comixHolders as Set<unknown> | undefined;
  if (holders) {
    for (const holder of holders) {
      if (!holder || typeof holder !== "object") continue;
      for (const name of Object.getOwnPropertyNames(holder)) {
        const found = keyOf(read(holder as Record<string, unknown>, name));
        if (found) return found;
      }
    }
  }
  for (const name of Object.getOwnPropertyNames(globalThis)) {
    const holder = read(scope, name);
    const direct = keyOf(holder);
    if (direct) return direct;
    if (!holder || typeof holder !== "object") continue;
    const proto = Object.getPrototypeOf(holder);
    if (proto !== null && proto !== Object.prototype) continue;
    for (const key of Object.getOwnPropertyNames(holder)) {
      const found = keyOf(read(holder as Record<string, unknown>, key));
      if (found) return found;
    }
  }
  return null;
};

scope.__comixKey = findKey();
