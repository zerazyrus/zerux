import { describe, expect, it } from "vite-plus/test";

import { defaultSshLabel, EMPTY_SSH_HOST, spreadSshHost, sshHostPort } from "./ssh-host-input";

const spread = (host: string, fields = {}) => {
  const draft = spreadSshHost({ ...EMPTY_SSH_HOST, host, ...fields });
  return [draft.username, draft.host, sshHostPort(draft)];
};

describe("spreadSshHost", () => {
  it.each([
    ["server", ["", "server", 22]],
    [" deploy@server:2222 ", ["deploy", "server", 2222]],
    ["ssh://deploy%40corp@server:2200/", ["deploy@corp", "server", 2200]],
    ["[2001:db8::1]:2222", ["", "2001:db8::1", 2222]],
    ["2001:db8::1", ["", "2001:db8::1", 22]],
    ["", ["", "", 22]],
  ])("reads %s", (typed, expected) => {
    expect(spread(typed)).toEqual(expected);
  });

  it("keeps the user and port typed in their own fields", () => {
    expect(spread("deploy@server:2222", { username: "root", port: "2200" })).toEqual([
      "root",
      "server",
      2200,
    ]);
  });

  it("reports a port that cannot be read instead of using another", () => {
    expect(spread("server:99999")[2]).toBeNull();
    expect(spread("ssh://server:abc")[2]).toBeNull();
    expect(spread("server", { port: "0" })[2]).toBeNull();
  });
});

it("tells hosts on one gateway apart by their port", () => {
  expect(defaultSshLabel("server", 22, "deploy")).toBe("deploy@server");
  expect(defaultSshLabel("2001:db8::1", 2222, "")).toBe("[2001:db8::1]:2222");
});
