(() => {
  // find-key.ts
  var scope = globalThis;
  var isKeyHolder = (value) => !!value && typeof value === "object" && typeof value.kid === "string" && typeof value.material === "function";
  var read = (holder, name) => {
    try {
      return holder[name];
    } catch {
      return;
    }
  };
  var keyOf = (value) => {
    if (!isKeyHolder(value))
      return null;
    const material = value.material();
    return material && material.length === 1088 ? `${value.kid},${Array.from(material).join(",")}` : null;
  };
  var findKey = () => {
    const holders = scope.__comixHolders;
    if (holders) {
      for (const holder of holders) {
        if (!holder || typeof holder !== "object")
          continue;
        for (const name of Object.getOwnPropertyNames(holder)) {
          const found = keyOf(read(holder, name));
          if (found)
            return found;
        }
      }
    }
    for (const name of Object.getOwnPropertyNames(globalThis)) {
      const holder = read(scope, name);
      const direct = keyOf(holder);
      if (direct)
        return direct;
      if (!holder || typeof holder !== "object")
        continue;
      const proto = Object.getPrototypeOf(holder);
      if (proto !== null && proto !== Object.prototype)
        continue;
      for (const key of Object.getOwnPropertyNames(holder)) {
        const found = keyOf(read(holder, key));
        if (found)
          return found;
      }
    }
    return null;
  };
  scope.__comixKey = findKey();
})();
