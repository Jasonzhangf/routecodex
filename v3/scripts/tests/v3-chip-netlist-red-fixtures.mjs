#!/usr/bin/env node
// Red-fixture mutation suite for `verify-v3-chip-netlist.mjs`.
// Verifies that each forbidden architectural regression is deterministically
// rejected:
// 1. handwritten `if` inside `@chip:circuit-pure`
// 2. handwritten `match` inside `@chip:circuit-pure`
// 3. handwritten `while let` inside `@chip:circuit-pure`
// 4. unregistered `StaticChain` circuit (`UNREGISTERED_CHIP`)
// 5. dead row in `@table:chips` (`DEAD_REGISTERED_CHIP`)
// 6. `Tier = "L0"` chip with `fan-in < 2` (`UNDERUSED_L0_CHIP`)
// 7. `Tier = "L0"` chip with empty `cold_policy` (`L0_EMPTY_COLD_POLICY`)
// 8. 1-chip `StaticChain` wrapper (`SINGLE_CHIP_SHELL`)

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { buildChipNetlist } from '../architecture/verify-v3-chip-netlist.mjs';

const gateScript = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../architecture/verify-v3-chip-netlist.mjs',
);

function withFixtureWorkspace(setupFn) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rc-chip-netlist-red-'));
  try {
    fs.mkdirSync(path.join(dir, 'src'), { recursive: true });
    // Base valid mini-workspace: 1 ontology object, 1 shared L0 chip reused across 2 circuits.
    fs.writeFileSync(
      path.join(dir, 'src', 'ontology.rs'),
      '// @table:objects module=test\npub struct Obj;\n',
      'utf8',
    );
    fs.writeFileSync(
      path.join(dir, 'src', 'registry.rs'),
      [
        'pub struct ChipRegistryRow {',
        '    pub chip_id: &\'static str,',
        '    pub tier: &\'static str,',
        '    pub cold_policy: &\'static str,',
        '    pub in_port: &\'static str,',
        '    pub out_port: &\'static str,',
        '    pub effect: &\'static str,',
        '    pub owner: &\'static str,',
        '    pub sealed_ref: &\'static str,',
        '}',
        '// @table:chips module=test',
        'pub const CHIP_REGISTRY: &[ChipRegistryRow] = &[',
        '    ChipRegistryRow {',
        '        chip_id: "test.l0.shared_gate",',
        '        tier: "L0",',
        '        cold_policy: "SharedGatePolicy",',
        '        in_port: "mid",',
        '        out_port: "out",',
        '        effect: "Pure",',
        '        owner: "test-crate",',
        '        sealed_ref: "",',
        '    },',
        '    ChipRegistryRow {',
        '        chip_id: "test.circuit.alpha",',
        '        tier: "L1",',
        '        cold_policy: "AlphaCold",',
        '        in_port: "in",',
        '        out_port: "out",',
        '        effect: "Pure",',
        '        owner: "test-crate",',
        '        sealed_ref: "",',
        '    },',
        '    ChipRegistryRow {',
        '        chip_id: "test.circuit.beta",',
        '        tier: "L1",',
        '        cold_policy: "BetaCold",',
        '        in_port: "in",',
        '        out_port: "out",',
        '        effect: "Pure",',
        '        owner: "test-crate",',
        '        sealed_ref: "",',
        '    },',
        '];',
      ].join('\n'),
      'utf8',
    );
    fs.writeFileSync(
      path.join(dir, 'src', 'pure_circuits.rs'),
      [
        '// @chip:circuit-pure',
        'pub fn alpha_circuit() -> impl CompositeChip<AlphaCold, u32, u32> {',
        '    StaticChain::bind_chips(',
        '        "test.circuit.alpha",',
        '        "in",',
        '        "out",',
        '        [',
        '            Chip::new("prep_alpha", "in", "mid", Effect::Pure, prep_alpha),',
        '            Chip::new("test.l0.shared_gate", "mid", "out", Effect::Pure, l0_shared_gate),',
        '        ],',
        '    )',
        '}',
        'pub fn beta_circuit() -> impl CompositeChip<BetaCold, u32, u32> {',
        '    StaticChain::bind_chips(',
        '        "test.circuit.beta",',
        '        "in",',
        '        "out",',
        '        [',
        '            Chip::new("prep_beta", "in", "mid", Effect::Pure, prep_beta),',
        '            Chip::new("test.l0.shared_gate", "mid", "out", Effect::Pure, l0_shared_gate),',
        '        ],',
        '    )',
        '}',
        '#[cfg(test)]',
        'mod tests {',
        '    fn allowed_test_branches(x: Option<u32>) -> u32 {',
        '        if let Some(v) = x { match v { 0 => 1, _ => v } } else { 0 }',
        '    }',
        '}',
      ].join('\n'),
      'utf8',
    );
    setupFn(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

const FLOOR_OPTS = { minPureFiles: 1, minReusedSteps: 1, minL0Chips: 1 };

// Baseline green sanity check (including #[cfg(test)] exemption)
withFixtureWorkspace((dir) => {
  const res = buildChipNetlist(dir, FLOOR_OPTS);
  assert.equal(res.topology_errors.length, 0);
  assert.equal(res.registry_errors.length, 0);
  assert.equal(res.reuse_errors.length, 0);
  assert.equal(res.zero_branch_errors.length, 0);
  assert.equal(res.ratchet_errors.length, 0);
});
process.stdout.write('[v3-chip-netlist-red] baseline-green: passed\n');

// Case 1: handwritten `if` inside @chip:circuit-pure
withFixtureWorkspace((dir) => {
  fs.appendFileSync(
    path.join(dir, 'src', 'pure_circuits.rs'),
    '\npub fn bad_if(flag: bool) -> u32 { if flag { 1 } else { 0 } }\n',
    'utf8',
  );
  const r = spawnSync(
    process.execPath,
    [gateScript, '--root', dir, '--min-pure-files', '1', '--min-reused-steps', '1', '--min-l0-chips', '1'],
    { encoding: 'utf8' },
  );
  assert.notEqual(r.status, 0, 'handwritten if must fail CLI gate');
  assert.match(r.stderr, /HANDWRITTEN_BRANCH_IN_CHIP/u);
});
process.stdout.write('[v3-chip-netlist-red] handwritten-if-in-pure-chip: failed as expected\n');

// Case 2: handwritten `match` inside @chip:circuit-pure
withFixtureWorkspace((dir) => {
  fs.appendFileSync(
    path.join(dir, 'src', 'pure_circuits.rs'),
    '\npub fn bad_match(x: u8) -> u8 { match x { 0 => 1, _ => 2 } }\n',
    'utf8',
  );
  const res = buildChipNetlist(dir, FLOOR_OPTS);
  assert.ok(res.zero_branch_errors.some((e) => e.kind === 'HANDWRITTEN_BRANCH_IN_CHIP' && e.keyword === 'match'));
});
process.stdout.write('[v3-chip-netlist-red] handwritten-match-in-pure-chip: failed as expected\n');

// Case 3: handwritten `while let` inside @chip:circuit-pure
withFixtureWorkspace((dir) => {
  fs.appendFileSync(
    path.join(dir, 'src', 'pure_circuits.rs'),
    '\npub fn bad_while_let(mut x: Option<u8>) { while let Some(_) = x.take() {} }\n',
    'utf8',
  );
  const res = buildChipNetlist(dir, FLOOR_OPTS);
  assert.ok(res.zero_branch_errors.some((e) => e.kind === 'HANDWRITTEN_BRANCH_IN_CHIP' && e.keyword === 'while let'));
});
process.stdout.write('[v3-chip-netlist-red] handwritten-while-let-in-pure-chip: failed as expected\n');

// Case 4: unregistered circuit
withFixtureWorkspace((dir) => {
  fs.appendFileSync(
    path.join(dir, 'src', 'pure_circuits.rs'),
    [
      'pub fn rogue_circuit() -> impl CompositeChip<BetaCold, u32, u32> {',
      '    StaticChain::bind_chips(',
      '        "test.circuit.rogue",',
      '        "in",',
      '        "out",',
      '        [',
      '            Chip::new("p1", "in", "mid", Effect::Pure, prep_beta),',
      '            Chip::new("test.l0.shared_gate", "mid", "out", Effect::Pure, l0_shared_gate),',
      '        ],',
      '    )',
      '}',
    ].join('\n'),
    'utf8',
  );
  const res = buildChipNetlist(dir, FLOOR_OPTS);
  assert.ok(res.registry_errors.some((e) => e.kind === 'UNREGISTERED_CHIP' && e.chip_id === 'test.circuit.rogue'));
});
process.stdout.write('[v3-chip-netlist-red] unregistered-circuit: failed as expected\n');

// Case 5: dead registered chip
withFixtureWorkspace((dir) => {
  const regPath = path.join(dir, 'src', 'registry.rs');
  const updated = fs.readFileSync(regPath, 'utf8').replace(
    '];',
    [
      '    ChipRegistryRow {',
      '        chip_id: "test.circuit.ghost",',
      '        tier: "L1",',
      '        cold_policy: "",',
      '        in_port: "in",',
      '        out_port: "out",',
      '        effect: "Pure",',
      '        owner: "test-crate",',
      '        sealed_ref: "",',
      '    },',
      '];',
    ].join('\n'),
  );
  fs.writeFileSync(regPath, updated, 'utf8');
  const res = buildChipNetlist(dir, FLOOR_OPTS);
  assert.ok(res.registry_errors.some((e) => e.kind === 'DEAD_REGISTERED_CHIP' && e.chip_id === 'test.circuit.ghost'));
});
process.stdout.write('[v3-chip-netlist-red] dead-registered-chip: failed as expected\n');

// Case 6: underused L0 chip (fan-in < 2)
withFixtureWorkspace((dir) => {
  const purePath = path.join(dir, 'src', 'pure_circuits.rs');
  const updated = fs
    .readFileSync(purePath, 'utf8')
    .replace(
      'Chip::new("test.l0.shared_gate", "mid", "out", Effect::Pure, l0_shared_gate),\n        ],\n    )\n}\n#[cfg(test)]',
      'Chip::new("bespoke_beta_gate", "mid", "out", Effect::Pure, bespoke_beta_gate),\n        ],\n    )\n}\n#[cfg(test)]',
    );
  fs.writeFileSync(purePath, updated, 'utf8');
  const res = buildChipNetlist(dir, { minPureFiles: 1, minReusedSteps: 0, minL0Chips: 1 });
  assert.ok(res.reuse_errors.some((e) => e.kind === 'UNDERUSED_L0_CHIP' && e.chip_id === 'test.l0.shared_gate'));
});
process.stdout.write('[v3-chip-netlist-red] underused-l0-chip: failed as expected\n');

// Case 7: L0 chip with empty cold_policy
withFixtureWorkspace((dir) => {
  const regPath = path.join(dir, 'src', 'registry.rs');
  const updated = fs.readFileSync(regPath, 'utf8').replace('cold_policy: "SharedGatePolicy"', 'cold_policy: ""');
  fs.writeFileSync(regPath, updated, 'utf8');
  const res = buildChipNetlist(dir, FLOOR_OPTS);
  assert.ok(res.reuse_errors.some((e) => e.kind === 'L0_EMPTY_COLD_POLICY' && e.chip_id === 'test.l0.shared_gate'));
});
process.stdout.write('[v3-chip-netlist-red] l0-empty-cold-policy: failed as expected\n');

// Case 8: 1-chip StaticChain wrapper shell
withFixtureWorkspace((dir) => {
  const purePath = path.join(dir, 'src', 'pure_circuits.rs');
  const updated = fs.readFileSync(purePath, 'utf8').replace(
    '            Chip::new("prep_beta", "in", "mid", Effect::Pure, prep_beta),\n            Chip::new("test.l0.shared_gate", "mid", "out", Effect::Pure, l0_shared_gate),',
    '            Chip::new("only_one_step", "in", "out", Effect::Pure, only_one_step),',
  );
  fs.writeFileSync(purePath, updated, 'utf8');
  const res = buildChipNetlist(dir, { minPureFiles: 1, minReusedSteps: 0, minL0Chips: 1 });
  assert.ok(res.reuse_errors.some((e) => e.kind === 'SINGLE_CHIP_SHELL' && e.circuit === 'test.circuit.beta'));
});
process.stdout.write('[v3-chip-netlist-red] single-chip-shell: failed as expected\n');
