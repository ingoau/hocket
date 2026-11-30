import { afterEach, describe, expect, it, vi } from "vitest";
import { useApp } from "./app";
import { whenJoinApplied } from "./join-applied";

const initial = useApp.getState().connection;
const connect = (coordinatorUrl: string | undefined, joinKey: boolean) => useApp.setState({ connection: { ...initial, coordinatorUrl, joinKey } });

describe("a join link's confirmation", () => {
  afterEach(() => useApp.setState({ connection: initial }));

  it("waits for the core to name the link's coordinator with a key", () => {
    connect("wss://old.example/ws", true);
    const applied = vi.fn();
    const off = whenJoinApplied(" wss://c.example/ws ", applied);
    connect("wss://c.example/ws", false);
    expect(applied).not.toHaveBeenCalled();
    connect("wss://c.example/ws", true);
    connect("wss://c.example/ws", true);
    expect(applied).toHaveBeenCalledTimes(1);
    off();
  });

  it("says so at once when the link is the one already in use", () => {
    connect("wss://c.example/ws", true);
    const applied = vi.fn();
    const off = whenJoinApplied("wss://c.example/ws", applied);
    expect(applied).toHaveBeenCalledTimes(1);
    // Nothing more when the core's ConnectionChanged comes after all.
    connect("wss://c.example/ws", true);
    expect(applied).toHaveBeenCalledTimes(1);
    off();
  });
});
