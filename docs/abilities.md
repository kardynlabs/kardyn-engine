# Abilities, cooldowns and status effects

The native 2D and 3D runtimes share `world.abilities`. Define an ability on an existing entity, then cast by ID. The engine checks the target, applies the effect and advances the timers on simulation ticks. The script handles controls and feedback.

## Define and cast

```ts
import type { WorldApi } from "../sdk/kardyn";

export function onInit(w: WorldApi) {
  w.assert(w.abilities.define("courier", "ignite", {
    cooldownTicks: 120,
    target: { tag: "training", range: 4, halfAngleDeg: 80 },
    effect: {
      id: "burn",
      durationTicks: 90,
      pulse: { intervalTicks: 30, damage: 1 },
    },
  }), "Invalid ignite");
}

export function onFixedUpdate(w: WorldApi) {
  if (w.isPaused()) return;
  if (w.input.wasKeyPressed("KeyK")) {
    const target = w.abilities.cast("courier", "ignite");
    if (target) w.log("Ignited " + target);
  }
}
```

Omit `target` to cast on the owner. A [target arc](combat.md#find-something-to-use) selects the nearest visible eligible entity, with ties resolved by name. It excludes the caster and defeated entities. Immediate `damage` and periodic damage require a living target with health. A buff can affect an actor without health.

A successful cast returns the affected name. A missing ability, invalid target, paused menu, silence, defeat, active cooldown or incompatible effect returns `null` and spends nothing. A cast can apply both an effect and immediate damage. The effect must succeed first. Scripts can choose whether to allow casting during a swing.

`cooldown(actor, id)` returns the remaining ticks, zero when the timer is ready, or `null` for an unknown actor or ability. It measures time only. At 60 Hz the example's cooldown lasts two seconds. An Ignite cast in `onFixedUpdate` on tick 100 deals damage at the end of ticks 129, 159 and 189 if the target survives. The next cast can start on tick 220.

## Temporary effects

```ts
const skills = w.abilities;
skills.apply("pilot", {
  id: "guard", durationTicks: 90, maxStacks: 2,
  modifiers: { meleeArmor: 1, focus: 3 },
});
const remaining = skills.status("pilot", "guard")?.remainingTicks ?? 0;
const focus = skills.modifier("pilot", "focus");
```

- `apply(actor, effect)` applies an effect directly. Reapplying an identical definition adds one stack up to `maxStacks` and refreshes the duration. A scheduled pulse keeps its deadline. A conflicting definition with the same active ID fails.
- `status(actor, id)` returns a detached view with the effect spec, stacks, remaining ticks and next pulse countdown. The countdown is `null` for a nonperiodic effect. An absent effect returns `null`.
- `remove(actor, id)` clears every stack immediately. It cancels pending pulses, including a pulse due later in the same step. Damage already dealt and the caster’s cooldown stay in effect. Removing an absent effect returns false. Pausing blocks casts, application and removal.
- `silence: true` blocks casts while active. `modifier(actor, key)` sums signed bonuses across stacks and effects. Missing keys return zero.
- At contact, Rust adds the attacker's `meleeDamage` to the base strike and subtracts the defender's `meleeArmor`. A fully absorbed hit causes no knockback. Direct and periodic damage bypass melee armor. The game chooses how to use other modifier names.

## Timing and limits

Each unpaused step runs scripts, navigation and melee, then advances cooldowns and effects before physics. A cast in `onFixedUpdate` counts that tick. Casts in collision callbacks or `onAfterFixedUpdate` start counting on the next unpaused step. A zero cooldown permits another cast immediately. A pulse due on the final tick lands before the effect expires. Zero health clears timers and active effects while retaining learned abilities for a revival.

Full snapshots include definitions, cooldowns, stacks and pulse timing. The Rust snapshot reader rejects out-of-range stacks, cooldowns and effect timers. Script reloads preserve them. Despawning or changing scenes discards them. Save slots contain persistent progress such as [equipment](inventory.md). Register abilities again when creating a new character.

Each entity can learn 64 abilities and carry 64 simultaneous effects. Repeating an identical definition keeps the timer. A conflicting definition fails. Each ability needs damage or an effect. Cooldowns range from 0 to 65535 ticks. Durations range from 1 to 65535 ticks. Pulse intervals must be positive and fit within the duration. Damage uses unsigned 32-bit points. Stacks default to one and cap at 255. Each effect accepts up to 32 integer modifiers from -100000 to 100000. IDs are nonblank strings of at most 128 UTF-8 bytes without control characters.

The standalone browser player returns false for definition, application and removal, null for casts, cooldowns and status, and zero for modifiers. See the [Beacon 03 example](../examples/third-person-3d/abilities.ts) for native controls, particles and cooldown bars.
