// The Markdown renderer and its dependencies use this ES2022 API at runtime.
if (typeof Object.hasOwn !== "function") {
  Object.defineProperty(Object, "hasOwn", {
    value(object: object, key: PropertyKey) {
      if (object == null) throw new TypeError("Expected an object");
      return Object.prototype.hasOwnProperty.call(object, key);
    },
    configurable: true,
    writable: true,
  });
}
