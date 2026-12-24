(() => {
  // prelude.ts
  var scope = globalThis;
  scope.navigator = { appCodeName: "Mozilla" };
  var keyHolders = new Set;
  scope.__comixHolders = keyHolders;
  Object.defineProperty = new Proxy(Object.defineProperty, {
    apply(define, self, args) {
      const holder = Reflect.apply(define, self, args);
      keyHolders.add(holder);
      return holder;
    }
  });
  scope.__t = (factory) => {
    let module;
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
  scope.__n = (getters, plain) => {
    const namespace = {};
    for (const [name, get] of Object.entries(getters)) {
      Object.defineProperty(namespace, name, { get, enumerable: true });
    }
    if (!plain) {
      Object.defineProperty(namespace, Symbol.toStringTag, { value: "Module" });
    }
    return namespace;
  };
  var copyProps = (target, source) => {
    if (source && typeof source === "object" || typeof source === "function") {
      for (const key of Object.getOwnPropertyNames(source)) {
        if (!Object.hasOwn(target, key) && key !== "default") {
          Object.defineProperty(target, key, {
            get: () => source[key],
            enumerable: true
          });
        }
      }
    }
    return target;
  };
  scope.__r = (value) => {
    const wrapper = value != null ? Object.create(Object.getPrototypeOf(value)) : {};
    return copyProps(Object.defineProperty(wrapper, "default", { value, enumerable: true }), value);
  };
})();
