// A small cooperative delivery. The dock receives another crate each minute,
// even when the last person left hours ago. The clinic is six steps east.
import { refuse } from "../src/refusal.js";

function position(state, handle) {
  return state.drivers[handle] ?? { x: 0, loaded: false };
}

export const harbor = {
  start(now) {
    return { dock: 4, delivered: 0, next: now + 60_000, drivers: {} };
  },
  advance({ state, now }) {
    if (now < state.next) return null;
    const deliveries = 1 + Math.floor((now - state.next) / 60_000);
    state.next += deliveries * 60_000;
    state.dock = Math.min(12, state.dock + deliveries);
    return state;
  },
  act({ state, player, action }) {
    const driver = position(state, player.handle);
    switch (action.kind) {
      case "east":
        if (driver.x >= 6) throw refuse("at-clinic");
        driver.x++;
        break;
      case "west":
        if (driver.x <= 0) throw refuse("at-dock");
        driver.x--;
        break;
      case "transfer":
        if (driver.x === 0) {
          if (driver.loaded) throw refuse("already-loaded");
          if (!state.dock) throw refuse("empty-dock");
          state.dock--;
          driver.loaded = true;
        } else if (driver.x === 6) {
          if (!driver.loaded) throw refuse("no-cargo");
          driver.loaded = false;
          state.delivered++;
        } else throw refuse("between-stops");
        break;
      default: throw refuse("unknown-action");
    }
    state.drivers[player.handle] = driver;
    return state;
  },
  // No other driver's inventory or hidden location is part of a player's view.
  view({ state, player, players }) {
    const driver = position(state, player.handle);
    const nearby = players.filter(p => Math.abs(position(state, p.handle).x - driver.x) <= 1);
    return { ...driver, delivered: state.delivered, dock: state.dock, nearby: nearby.map(p => p.handle) };
  },
  nearby({ state, from, to }) {
    return Math.abs(position(state, from.handle).x - position(state, to.handle).x) <= 1;
  },
};
