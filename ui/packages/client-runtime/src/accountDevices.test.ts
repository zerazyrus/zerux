import * as DateTime from "effect/DateTime";
import type { AuthClientSession, AuthConnectDevice } from "@zerux/contracts/auth";
import { expect, it } from "vite-plus/test";

import { unseenDevices } from "./accountDevices.ts";

const device = (id: string, at: number): AuthConnectDevice => ({
  proofKeyThumbprint: id,
  verificationCode: "1234",
  approvedAt: DateTime.makeUnsafe(at),
});
const session = (current: boolean, id?: string) =>
  ({ current, ...(id ? { proofKeyThumbprint: id } : {}) }) as AuthClientSession;

it("announces devices that came since the last look, but never the one looking", () => {
  const connectDevices = [device("old", 10), device("this", 20), device("other", 30)];
  const clientSessions = [session(false, "other"), session(true, "this")];
  const { unseen, newest } = unseenDevices({ clientSessions, connectDevices }, 10);
  expect(unseen.map((one) => one.proofKeyThumbprint)).toEqual(["other"]);
  expect(newest).toBe(30);
  // A window that signed in without the account has no device of its own.
  expect(
    unseenDevices({ clientSessions: [session(true)], connectDevices }, 10).unseen,
  ).toHaveLength(2);
  expect(unseenDevices({ clientSessions, connectDevices }, undefined).unseen).toEqual([]);
});
