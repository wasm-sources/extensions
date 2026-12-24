type Exports = Record<string, unknown>;
type Module = { exports: Exports };
type Factory = (exports: Exports, module: Module) => void;
type Getters = Record<string, () => unknown>;

const scope = globalThis as unknown as Record<string, unknown>;
scope.navigator = { appCodeName: "Mozilla" };

const keyHolders = new Set<unknown>();
scope.__comixHolders = keyHolders;
Object.defineProperty = new Proxy(Object.defineProperty, {
  apply(define, self, args: Parameters<typeof Object.defineProperty>) {
    const holder = Reflect.apply(define, self, args);
    keyHolders.add(holder);
    return holder;
  },
});

scope.__t = (factory: Factory | null) => {
  let module: Module | undefined;
  let pending = factory;
  return () => {
    if (!module) {
      module = { exports: {} };
      pending?.(module.exports, module);
      pending = null;
    }
    return module.exports;
  };
};

scope.__n = (getters: Getters, plain?: unknown) => {
  const namespace: Exports = {};
  for (const [name, get] of Object.entries(getters)) {
    Object.defineProperty(namespace, name, { get, enumerable: true });
  }
  if (!plain) {
    Object.defineProperty(namespace, Symbol.toStringTag, { value: "Module" });
  }
  return namespace;
};

const copyProps = (target: object, source: unknown) => {
  if ((source && typeof source === "object") || typeof source === "function") {
    for (const key of Object.getOwnPropertyNames(source)) {
      if (!Object.hasOwn(target, key) && key !== "default") {
        Object.defineProperty(target, key, {
          get: () => (source as Record<string, unknown>)[key],
          enumerable: true,
        });
      }
    }
  }
  return target;
};

scope.__r = (value: unknown) => {
  const wrapper =
    value != null ? Object.create(Object.getPrototypeOf(value)) : {};
  return copyProps(
    Object.defineProperty(wrapper, "default", { value, enumerable: true }),
    value,
  );
};
