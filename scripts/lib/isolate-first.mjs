// Isolation, as a module of its own. A script that runs Erden, its tests or its benchmarks outside vitest imports this
// first: ES modules evaluate their imports in order, so every module the script imports after it, and everything those
// do at load (a compiler run, a temporary directory), already sees the environment built from scratch and the
// temporary home of scripts/lib/isolated-home.mjs. This module and what it imports must do nothing else at load
// (scripts/test/isolate-first.test.mjs checks that).
import { isolateProcessHome } from './isolated-home.mjs';

/** The scripts' own inputs, kept as they are: the benchmarks' command, setup, teardown and artifact. */
export const SCRIPT_INPUTS = Object.freeze([
    'ERDEN_BENCH_COMMAND',
    'ERDEN_BENCH_SETUP',
    'ERDEN_BENCH_TEARDOWN',
    'ERDEN_BENCH_ARTIFACT',
]);

isolateProcessHome({ keep: SCRIPT_INPUTS });
