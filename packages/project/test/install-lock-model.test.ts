import { createHash } from 'node:crypto';
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import {
    acquireInstallLockSteps,
    holdsInstallLockSteps,
    type HeldInstallLock,
    type InstallLockContext,
    type InstallLockFileIdentity,
    type InstallLockStep,
    PROJECT_INSTALL_LOCK,
    releaseInstallLockSteps,
    STALE_PROJECT_INSTALL_LOCK_MILLISECONDS,
} from '../src/project-dependency-state/install-lock.js';

/*
 * Model checking of the project install lock. The protocol's own step functions (the generators the real lock runs)
 * run here against an in-memory filesystem, one filesystem call per step. A depth-first search enumerates every
 * interleaving of the actors' steps, a crash of any actor before any of its steps, and (where enabled) a failed
 * record write (ENOSPC). Two interleavings that reach the same filesystem, the same crashed actors and, for each
 * actor, the same sequence of call results, reach the same state (an actor's future depends only on what its calls
 * returned, including which processes it saw running), so each state is expanded once. A state keeps each actor's
 * call results; expanding it rebuilds only the stepping actor by feeding its generator those results again.
 *
 * Each actor acquires the lock, then twice checks it still holds it and takes an irreversible step, then releases.
 * The irreversible step is a step of its own, after the check, as in the real commands (a check and a later write
 * are separate calls). Invariants:
 * - mutual exclusion: no actor takes an irreversible step while another actor, between its ownership check and its
 *   step, takes one too;
 * - nothing is left behind: once every actor finished or crashed, every remaining lock or claim belongs to a crashed
 *   actor (or the dead holder the run starts with); a new command then acquires and releases the lock and leaves
 *   nothing (at once, unless a remaining file has no complete record, which waits out the 10 minutes; after them in
 *   any case).
 *
 * Holders are judged gone exactly when they crashed (the pid rule on one host): a holder that is merely slow for
 * 10 minutes is beyond what any lock in the filesystem can rule out.
 */

const ROOT = '/project';
const NOW = 1_800_000_000_000;
const DEAD_PID = 99;
const LOCK_PATH = join(ROOT, PROJECT_INSTALL_LOCK);

interface Inode {
    readonly data: Uint8Array;
    readonly mtimeNs: bigint;
    /** The actor that created it; 0 for the files the run starts with. */
    readonly creator: number;
}

type ModelStep =
    | InstallLockStep
    | Readonly<{ op: 'rename'; from: string; to: string }>
    | Readonly<{ op: 'link'; from: string; to: string }>
    | Readonly<{ op: 'critical' }>
    | Readonly<{ op: 'begin' }>;

type Program = Generator<ModelStep, string, unknown>;

/** A handle names its inode by number, so it means the same in every copy of the filesystem. */
interface Handle {
    readonly ino: bigint;
}

class ModelError extends Error {
    constructor(readonly code: string) {
        super(code);
    }
}

type Outcome = Readonly<{ value?: unknown; error?: string }>;

interface ActorState {
    readonly id: number;
    /** What each of its calls returned, in order. */
    readonly outcomes: Outcome[];
    /** What each of its liveness questions was answered, in order. */
    readonly liveness: boolean[];
    pending: ModelStep | null;
    status: string;
    digest: string;
    /** Between an ownership check and its irreversible step. */
    open: boolean;
    /** Another actor took an irreversible step while this one was open. */
    tainted: boolean;
}

interface World {
    readonly files: Map<string, bigint>;
    readonly inodes: Map<bigint, Inode>;
    readonly dead: Set<number>;
    readonly actors: ActorState[];
    violation: string | null;
    trace: Trace | null;
    /** The actor that took the last turn, and how many turns so far preempted an actor that could go on. */
    last: number;
    preemptions: number;
}

interface Trace {
    readonly line: string;
    readonly previous: Trace | null;
}

type Transition = Readonly<{ actor: number; kind: 'step' | 'crash' | 'fail' }>;

interface Scenario {
    readonly actors: number;
    /** What the project root holds when the actors start. */
    readonly initial: 'empty' | 'dead-holder' | 'unwritten-aged';
    readonly writeFailures: boolean;
    /** At most this many actors crash in one run. */
    readonly maxCrashes: number;
    readonly algorithm: 'claims' | 'tombstone';
    /** Explore only interleavings with at most this many preemptions (unbounded when absent). */
    readonly maxPreemptions?: number;
}

function pidOf(actor: number): number {
    return 1000 + actor;
}

function identity(ino: bigint, inode: Inode): InstallLockFileIdentity {
    return { dev: 1n, ino, mtimeNs: inode.mtimeNs, isFile: true };
}

function clone(world: World): World {
    return {
        files: new Map(world.files),
        inodes: new Map(world.inodes),
        dead: new Set(world.dead),
        actors: world.actors.map((actor) => ({
            ...actor,
            outcomes: [...actor.outcomes],
            liveness: [...actor.liveness],
        })),
        violation: world.violation,
        trace: world.trace,
        last: world.last,
        preemptions: world.preemptions,
    };
}

/** Performs one filesystem call for actor `id`; returns its result or throws a ModelError with an errno code. */
function perform(world: World, id: number, step: ModelStep): unknown {
    const { files, inodes } = world;
    switch (step.op) {
        case 'open': {
            const existing = files.get(step.path);
            if (step.flags === 'wx') {
                if (existing !== undefined) {
                    throw new ModelError('EEXIST');
                }
                let ino = BigInt(id * 1000 + 1);
                while (inodes.has(ino)) {
                    ino += 1n;
                }
                inodes.set(ino, { data: new Uint8Array(), mtimeNs: BigInt(NOW) * 1_000_000n, creator: id });
                files.set(step.path, ino);
                return { ino } satisfies Handle;
            }
            if (existing === undefined) {
                throw new ModelError('ENOENT');
            }
            return { ino: existing } satisfies Handle;
        }
        case 'read':
            return (inodes.get((step.handle as Handle).ino) as Inode).data;
        case 'write': {
            const { ino } = step.handle as Handle;
            const inode = inodes.get(ino) as Inode;
            const data = new Uint8Array(inode.data.byteLength + step.bytes.byteLength);
            data.set(inode.data);
            data.set(step.bytes, inode.data.byteLength);
            inodes.set(ino, { ...inode, data });
            return undefined;
        }
        case 'sync':
        case 'close':
            return undefined;
        case 'fstat': {
            const { ino } = step.handle as Handle;
            return identity(ino, inodes.get(ino) as Inode);
        }
        case 'lstat': {
            const ino = files.get(step.path);
            return ino === undefined ? null : identity(ino, inodes.get(ino) as Inode);
        }
        case 'unlink':
            return files.delete(step.path);
        case 'list':
            return [...files.keys()].map((path) => path.slice(ROOT.length + 1)).sort();
        case 'rename': {
            const ino = files.get(step.from);
            if (ino === undefined) {
                throw new ModelError('ENOENT');
            }
            files.delete(step.from);
            files.set(step.to, ino);
            return undefined;
        }
        case 'link': {
            const ino = files.get(step.from);
            if (ino === undefined) {
                throw new ModelError('ENOENT');
            }
            if (files.has(step.to)) {
                throw new ModelError('EEXIST');
            }
            files.set(step.to, ino);
            return undefined;
        }
        case 'critical':
        case 'begin':
            throw new Error('ghost steps are not filesystem calls');
    }
}

function serialize(value: unknown): string {
    if (value === undefined) {
        return 'undefined';
    }
    return JSON.stringify(value, (_key, item: unknown) =>
        typeof item === 'bigint'
            ? `${item.toString()}n`
            : item instanceof Uint8Array
              ? Buffer.from(item).toString('hex')
              : item,
    );
}

function digest(previous: string, entry: string): string {
    return createHash('sha1').update(previous).update('\0').update(entry).digest('hex');
}

function contextFor(world: World, actor: ActorState, now: number): InstallLockContext {
    let tokens = 0;
    let asked = 0;
    return {
        projectRoot: ROOT,
        token: () => `actor${String(actor.id)}-token-${String((tokens += 1))}`,
        pid: pidOf(actor.id),
        hostname: 'model-host',
        now: () => now,
        // Answered as recorded while the actor is rebuilt, and recorded when asked anew.
        processRuns: (pid) => {
            asked += 1;
            if (asked <= actor.liveness.length) {
                return actor.liveness[asked - 1] as boolean;
            }
            const runs = !world.dead.has(pid);
            actor.liveness.push(runs);
            actor.digest = digest(actor.digest, `runs ${String(pid)} ${String(runs)}`);
            return runs;
        },
    };
}

/**
 * Rebuilds the actor's generator from its recorded outcomes and runs it to its next call, setting its pending call or
 * final status. A `begin` it reaches anew opens its window; `begin` steps take no turn.
 */
function rebuild(world: World, actor: ActorState, scenario: Scenario): void {
    const program = holdAndAct(contextFor(world, actor, NOW), scenario.algorithm);
    let fed = 0;
    let outcome: Outcome | null = null;
    for (;;) {
        let next: IteratorResult<ModelStep, string>;
        try {
            next =
                outcome === null
                    ? program.next()
                    : outcome.error !== undefined
                      ? program.throw(new ModelError(outcome.error))
                      : program.next(outcome.value);
        } catch (error) {
            const code = (error as { code?: string }).code;
            actor.status = code === 'PROJECT_DEPENDENCY_STATE_BUSY' ? 'busy' : `threw ${String(code)}`;
            actor.pending = null;
            actor.open = false;
            return;
        }
        if (next.done === true) {
            actor.status = next.value;
            actor.pending = null;
            actor.open = false;
            return;
        }
        if (next.value.op === 'begin') {
            if (fed === actor.outcomes.length) {
                actor.open = true;
                actor.tainted = false;
            }
            outcome = { value: undefined };
            continue;
        }
        if (fed === actor.outcomes.length) {
            if (INVISIBLE.has(next.value.op)) {
                // Commutes with every other actor's step: taken at once, so it is no interleaving point.
                const value = perform(world, actor.id, next.value);
                actor.outcomes.push({ value });
                actor.digest = digest(actor.digest, serialize(value));
            } else {
                actor.pending = next.value;
                return;
            }
        }
        outcome = actor.outcomes[fed] as Outcome;
        fed += 1;
    }
}

/**
 * Calls whose result and effect no other actor's step can change or see: sync and close do nothing here, and fstat of
 * an open file returns its inode number and mtime, which never change in the model (no heartbeat).
 */
const INVISIBLE: ReadonlySet<ModelStep['op']> = new Set(['sync', 'close', 'fstat']);

function describeStep(actor: ActorState, kind: Transition['kind']): string {
    const step = actor.pending as ModelStep;
    const target = 'path' in step ? step.path : 'from' in step ? `${step.from} -> ${step.to}` : '';
    return `actor ${String(actor.id)} ${kind === 'step' ? '' : `${kind} at `}${step.op} ${target.replaceAll(`${ROOT}/`, '')}`;
}

/** The world after `transition`, which must be enabled in `world`. */
function apply(world: World, transition: Transition, scenario: Scenario): World {
    const child = clone(world);
    const actor = child.actors[transition.actor] as ActorState;
    const step = actor.pending as ModelStep;
    child.trace = { line: describeStep(actor, transition.kind), previous: world.trace };
    if (world.last !== transition.actor && world.last >= 0 && world.actors[world.last]?.pending != null) {
        child.preemptions += 1;
    }
    child.last = transition.actor;
    if (transition.kind === 'crash') {
        actor.status = 'crashed';
        actor.pending = null;
        actor.open = false;
        child.dead.add(pidOf(actor.id));
        actor.digest = digest(actor.digest, 'crash');
        return child;
    }
    let outcome: Outcome;
    if (step.op === 'critical') {
        if (actor.tainted) {
            child.violation = `actor ${String(actor.id)} took an irreversible step after another took one inside its check-to-step window`;
        }
        for (const other of child.actors) {
            if (other !== actor && other.open) {
                other.tainted = true;
            }
        }
        actor.open = false;
        outcome = { value: undefined };
    } else if (transition.kind === 'fail') {
        outcome = { error: 'ENOSPC' };
    } else {
        try {
            outcome = { value: perform(child, actor.id, step) };
        } catch (error) {
            if (!(error instanceof ModelError)) {
                throw error;
            }
            outcome = { error: error.code };
        }
    }
    actor.outcomes.push(outcome);
    actor.digest = digest(actor.digest, outcome.error ?? serialize(outcome.value));
    rebuild(child, actor, scenario);
    return child;
}

function* holdAndAct(context: InstallLockContext, algorithm: 'claims' | 'tombstone'): Program {
    let held: HeldInstallLock;
    try {
        held = algorithm === 'claims' ? yield* acquireInstallLockSteps(context) : yield* tombstoneAcquire(context);
    } catch (error) {
        if ((error as { code?: string }).code === 'PROJECT_DEPENDENCY_STATE_BUSY') {
            return 'busy';
        }
        throw error;
    }
    for (let step = 0; step < 2; step += 1) {
        yield { op: 'begin' };
        if (!(yield* holdsInstallLockSteps(context, held))) {
            yield* release(context, held, algorithm);
            return 'lost';
        }
        yield { op: 'critical' };
    }
    yield* release(context, held, algorithm);
    return 'done';
}

function* release(context: InstallLockContext, held: HeldInstallLock, algorithm: 'claims' | 'tombstone'): Program {
    if (algorithm === 'claims') {
        yield* releaseInstallLockSteps(context, held);
    } else {
        yield* tombstoneRelease(context, held);
    }
    return '';
}

/*
 * The takeover first proposed for the sentinel's replacement, for comparison: rename the lock judged abandoned to a
 * tombstone, compare the tombstone with the judged lock, and put back (link, never clobbering) a live lock moved by
 * mistake. The search below finds its counterexample.
 */
function* tombstoneAcquire(context: InstallLockContext): Generator<ModelStep, HeldInstallLock, unknown> {
    const busy = Object.assign(new Error('busy'), { code: 'PROJECT_DEPENDENCY_STATE_BUSY' });
    for (let attempt = 0; attempt < 3; attempt += 1) {
        const token = context.token();
        try {
            const handle = yield { op: 'open', path: LOCK_PATH, flags: 'wx' };
            const created = (yield { op: 'fstat', handle: handle as object }) as InstallLockFileIdentity;
            const record = { format: 'erden.project-install-lock/v1', token, pid: context.pid, hostname: 'model-host' };
            yield { op: 'write', handle: handle as object, bytes: new TextEncoder().encode(JSON.stringify(record)) };
            yield { op: 'close', handle: handle as object };
            return { dev: created.dev, ino: created.ino, token };
        } catch (error) {
            if ((error as ModelError).code !== 'EEXIST') {
                throw error;
            }
        }
        const judged = yield* tombstoneRead(LOCK_PATH);
        if (judged === null) {
            continue;
        }
        if (judged.record === null || context.processRuns(judged.record.pid)) {
            throw busy;
        }
        const tomb = `${LOCK_PATH}.tomb-${token}`;
        try {
            yield { op: 'rename', from: LOCK_PATH, to: tomb };
        } catch {
            continue;
        }
        const moved = yield* tombstoneRead(tomb);
        if (
            moved !== null &&
            moved.identity.ino === judged.identity.ino &&
            moved.record?.token === judged.record.token
        ) {
            yield { op: 'unlink', path: tomb };
            continue;
        }
        try {
            yield { op: 'link', from: tomb, to: LOCK_PATH };
        } catch {
            // A new lock took the path: the moved holder lost its lock, and its own check must see that.
        }
        yield { op: 'unlink', path: tomb };
        throw busy;
    }
    throw busy;
}

function* tombstoneRelease(context: InstallLockContext, held: HeldInstallLock): Generator<ModelStep, void, unknown> {
    const tomb = `${LOCK_PATH}.tomb-${held.token}-release`;
    try {
        yield { op: 'rename', from: LOCK_PATH, to: tomb };
    } catch {
        return;
    }
    const moved = yield* tombstoneRead(tomb);
    if (moved === null || moved.identity.ino !== held.ino || moved.record?.token !== held.token) {
        try {
            yield { op: 'link', from: tomb, to: LOCK_PATH };
        } catch {
            // Lost.
        }
    }
    yield { op: 'unlink', path: tomb };
    void context;
}

function* tombstoneRead(
    path: string,
): Generator<
    ModelStep,
    { identity: InstallLockFileIdentity; record: { token: string; pid: number } | null } | null,
    unknown
> {
    let handle: unknown;
    try {
        handle = yield { op: 'open', path, flags: 'r' };
    } catch {
        return null;
    }
    const found = (yield { op: 'fstat', handle: handle as object }) as InstallLockFileIdentity;
    const bytes = (yield { op: 'read', handle: handle as object }) as Uint8Array;
    yield { op: 'close', handle: handle as object };
    try {
        return {
            identity: found,
            record: JSON.parse(new TextDecoder().decode(bytes)) as { token: string; pid: number },
        };
    } catch {
        return { identity: found, record: null };
    }
}

function initialWorld(scenario: Scenario): World {
    const world: World = {
        files: new Map(),
        inodes: new Map(),
        dead: new Set([DEAD_PID]),
        actors: [],
        violation: null,
        trace: null,
        last: -1,
        preemptions: 0,
    };
    if (scenario.initial === 'dead-holder') {
        world.files.set(LOCK_PATH, 1n);
        world.inodes.set(1n, {
            data: new TextEncoder().encode(
                `${JSON.stringify({ format: 'erden.project-install-lock/v1', token: 'dead-holder-token', pid: DEAD_PID, hostname: 'model-host' })}\n`,
            ),
            mtimeNs: BigInt(NOW) * 1_000_000n,
            creator: 0,
        });
    } else if (scenario.initial === 'unwritten-aged') {
        world.files.set(LOCK_PATH, 1n);
        world.inodes.set(1n, {
            data: new Uint8Array(),
            mtimeNs: BigInt(NOW - STALE_PROJECT_INSTALL_LOCK_MILLISECONDS - 60_000) * 1_000_000n,
            creator: 0,
        });
    }
    for (let index = 0; index < scenario.actors; index += 1) {
        const actor: ActorState = {
            id: index + 1,
            outcomes: [],
            liveness: [],
            pending: null,
            status: 'running',
            digest: '',
            open: false,
            tainted: false,
        };
        world.actors.push(actor);
        rebuild(world, actor, scenario);
    }
    return world;
}

function stateKey(world: World, scenario: Scenario): string {
    const hash = createHash('sha1');
    for (const [path, ino] of [...world.files.entries()].sort(([left], [right]) => (left < right ? -1 : 1))) {
        const inode = world.inodes.get(ino) as Inode;
        hash.update(
            `${path}=${ino.toString()}:${inode.mtimeNs.toString()}:${Buffer.from(inode.data).toString('hex')}\n`,
        );
    }
    for (const actor of world.actors) {
        hash.update(`${actor.status}|${actor.digest}|${String(actor.open)}|${String(actor.tainted)}\n`);
    }
    if (scenario.maxPreemptions !== undefined) {
        hash.update(`${String(world.last)}|${String(world.preemptions)}`);
    }
    return hash.digest('hex');
}

function enabled(world: World, scenario: Scenario): Transition[] {
    const transitions: Transition[] = [];
    const crashes = world.actors.filter((actor) => actor.status === 'crashed').length;
    const bound = scenario.maxPreemptions ?? Number.POSITIVE_INFINITY;
    const lastCanGoOn = world.last >= 0 && world.actors[world.last]?.pending != null;
    world.actors.forEach((actor, index) => {
        if (actor.pending === null) {
            return;
        }
        if (lastCanGoOn && index !== world.last && world.preemptions >= bound) {
            return;
        }
        transitions.push({ actor: index, kind: 'step' });
        if (crashes < scenario.maxCrashes && actor.pending.op !== 'critical') {
            transitions.push({ actor: index, kind: 'crash' });
        }
        if (scenario.writeFailures && actor.pending.op === 'write') {
            transitions.push({ actor: index, kind: 'fail' });
        }
    });
    return transitions;
}

function recordIsComplete(inode: Inode): boolean {
    try {
        const value = JSON.parse(new TextDecoder().decode(inode.data)) as { token?: unknown };
        return typeof value.token === 'string';
    } catch {
        return false;
    }
}

/** Runs a new command (the real protocol) to completion alone at `now`, every actor's process gone. */
function freshCommand(world: World, now: number): { status: string; files: string[] } {
    const fresh = clone(world);
    for (const actor of fresh.actors) {
        fresh.dead.add(pidOf(actor.id));
    }
    const actor: ActorState = {
        id: 9,
        outcomes: [],
        liveness: [],
        pending: null,
        status: 'running',
        digest: '',
        open: false,
        tainted: false,
    };
    const program = holdAndAct(contextFor(fresh, actor, now), 'claims');
    let next = program.next();
    for (let guard = 0; next.done !== true; guard += 1) {
        if (guard > 10_000) {
            throw new Error('a lone command does not terminate');
        }
        const step = next.value;
        if (step.op === 'begin' || step.op === 'critical') {
            next = program.next();
            continue;
        }
        let result: unknown;
        try {
            result = perform(fresh, actor.id, step);
        } catch (error) {
            next = program.throw(error);
            continue;
        }
        next = program.next(result);
    }
    return { status: next.value, files: [...fresh.files.keys()] };
}

function check(world: World, scenario: Scenario): string | null {
    if (world.violation !== null) {
        return world.violation;
    }
    // A failed record write fails that command (after it removed what it created); anything else thrown is a bug.
    if (world.actors.some((actor) => actor.status.startsWith('threw') && actor.status !== 'threw ENOSPC')) {
        return `an actor failed: ${world.actors.map((actor) => actor.status).join(', ')}`;
    }
    if (world.actors.some((actor) => actor.pending !== null) || scenario.algorithm === 'tombstone') {
        return null;
    }
    const crashed = new Set(world.actors.filter((actor) => actor.status === 'crashed').map((actor) => actor.id));
    for (const [path, ino] of world.files) {
        const { creator } = world.inodes.get(ino) as Inode;
        if (creator !== 0 && !crashed.has(creator)) {
            return `${path} was left by actor ${String(creator)}, which finished`;
        }
    }
    const later = freshCommand(world, NOW + STALE_PROJECT_INSTALL_LOCK_MILLISECONDS + 60_000);
    if (later.status !== 'done' || later.files.length > 0) {
        return `a new command 10 minutes later: ${later.status}, leaving ${later.files.join(', ')}`;
    }
    if ([...world.files.values()].every((ino) => recordIsComplete(world.inodes.get(ino) as Inode))) {
        const now = freshCommand(world, NOW);
        if (now.status !== 'done' || now.files.length > 0) {
            return `a new command at once: ${now.status}, leaving ${now.files.join(', ')}`;
        }
    }
    return null;
}

interface Result {
    readonly states: number;
    readonly transitions: number;
    readonly terminals: number;
    readonly counterexample: ReadonlyArray<string> | null;
}

function lines(trace: Trace | null): string[] {
    const out: string[] = [];
    for (let at = trace; at !== null; at = at.previous) {
        out.unshift(at.line);
    }
    return out;
}

function explore(scenario: Scenario): Result {
    const start = initialWorld(scenario);
    const visited = new Set<string>([stateKey(start, scenario)]);
    const stack: World[] = [start];
    let transitions = 0;
    let terminals = 0;
    while (stack.length > 0) {
        const world = stack.pop() as World;
        const failure = check(world, scenario);
        if (failure !== null) {
            return { states: visited.size, transitions, terminals, counterexample: [...lines(world.trace), failure] };
        }
        const next = enabled(world, scenario);
        if (next.length === 0) {
            terminals += 1;
            continue;
        }
        for (const transition of next) {
            transitions += 1;
            const child = apply(world, transition, scenario);
            const key = stateKey(child, scenario);
            if (!visited.has(key)) {
                visited.add(key);
                stack.push(child);
            }
        }
    }
    return { states: visited.size, transitions, terminals, counterexample: null };
}

describe('the project install lock, model-checked over every interleaving', () => {
    const scenarios: ReadonlyArray<readonly [string, Scenario]> = [
        [
            'two commands on a free project, any crashing or failing to write',
            { actors: 2, initial: 'empty', writeFailures: true, maxCrashes: 2, algorithm: 'claims' },
        ],
        [
            'two commands taking over a dead holder, any crashing or failing to write',
            { actors: 2, initial: 'dead-holder', writeFailures: true, maxCrashes: 2, algorithm: 'claims' },
        ],
        [
            'two commands taking over a lock never written, 10 minutes old',
            { actors: 2, initial: 'unwritten-aged', writeFailures: true, maxCrashes: 2, algorithm: 'claims' },
        ],
        [
            'three commands taking over a dead holder, any one crashing, with at most two preemptions',
            {
                actors: 3,
                initial: 'dead-holder',
                writeFailures: false,
                maxCrashes: 1,
                algorithm: 'claims',
                maxPreemptions: 2,
            },
        ],
    ];
    it.each(scenarios)(
        '%s',
        (_name, scenario) => {
            const result = explore(scenario);
            expect(result.counterexample).toBeNull();
            expect(result.terminals).toBeGreaterThan(0);
            process.stderr.write(
                `install-lock model: ${_name}: ${String(result.states)} states, ${String(result.transitions)} transitions, ${String(result.terminals)} terminal states\n`,
            );
        },
        600_000,
    );

    it('finds the counterexample of the tombstone takeover with three commands', () => {
        const result = explore({
            actors: 3,
            initial: 'dead-holder',
            writeFailures: false,
            maxCrashes: 0,
            algorithm: 'tombstone',
        });
        expect(result.counterexample).not.toBeNull();
        process.stderr.write(
            `install-lock model: tombstone counterexample:\n  ${(result.counterexample ?? []).join('\n  ')}\n`,
        );
    }, 600_000);
});
