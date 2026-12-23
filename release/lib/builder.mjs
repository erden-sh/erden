// How a release build's container shares the host: a CPU cap and the lowest scheduling priority inside it.
//
// `docker run` starts the container's processes at nice 0 whatever the docker CLI runs at, so a niced gate's build
// would still compete at full priority with the host's services. Neither setting reaches the build's output: the
// toolchain, flags, epoch and image are what the build records name, and they are unchanged.
import { availableParallelism } from 'node:os';

/** The `docker run --cpus` value: ERDEN_BUILDER_CPUS when set, else 4 or the host's CPUs if it has fewer. */
export function builderCpus(environment = process.env, cpus = availableParallelism()) {
    const requested = environment.ERDEN_BUILDER_CPUS;
    if (requested === undefined || requested === '') {
        return String(Math.min(4, cpus));
    }
    if (!/^(?:\d+(?:\.\d+)?|\.\d+)$/u.test(requested) || Number(requested) <= 0) {
        throw new Error(`ERDEN_BUILDER_CPUS must be a positive number of CPUs, not ${JSON.stringify(requested)}`);
    }
    return requested;
}

/** The arguments that run `command` under `sh -c` at the lowest priority, after the image in `docker run`. */
export function nicedShell(command) {
    return ['nice', '-n', '19', 'sh', '-c', command];
}
