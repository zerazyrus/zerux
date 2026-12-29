// Loaded into the OMP that Zerux runs, beside the variables PI_PROXY_CLOUDGO_*: OMP asks its models
// through those, and this sends the rest of what goes to the gateway (model list, budget) the same way.
export default function zeruxGateway(pi) {
  pi.setLabel("zerux-gateway");
  const host = process.env.ZERUX_GATEWAY_HOST;
  const proxy = process.env.PI_PROXY_CLOUDGO_CC;
  const mark = Symbol.for("zerux-gateway");
  const plain = globalThis.fetch;
  if (!host || !proxy || plain[mark]) return;
  const routed = (input, init) => {
    const url = input instanceof Request ? input.url : String(input);
    return plain(input, URL.canParse(url) && new URL(url).host === host ? { proxy, ...init } : init);
  };
  globalThis.fetch = Object.assign(routed, { preconnect: plain.preconnect, [mark]: true });
}
