// native-cli/src/generated/known_answers.rs: the known-answer tests of the two engines on linux-x64-gnu, as their
// resolvers run them (`knownAnswer` in reasoner/distribution/src/index.js and shacl/distribution/src/index.js).
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const RUNTIME_KEY = 'linux:x64:glibc';

/** The one spawn timeout of a resolver's `knownAnswer`. */
function spawnTimeout(source) {
    const matches = [...source.matchAll(/^ {8}timeout: ([0-9_]+),$/gmu)];
    if (matches.length !== 1) {
        throw new Error('a resolver no longer has the one known-answer timeout the front reads');
    }
    return Number(matches[0][1].replaceAll('_', ''));
}

export async function render({ repository, load, rustRaw, sha256, HEADER }) {
    const reasoner = await load('reasoner/distribution/src/index.js');
    const shacl = await load('shacl/distribution/src/index.js');
    const shaclArtifacts = await load('shacl/distribution/src/artifacts.js');
    const reasonerExpected = reasoner.QUALIFIED_REASONER_ARTIFACTS[RUNTIME_KEY];
    const shaclExpected = shacl.QUALIFIED_SHACL_ARTIFACTS[RUNTIME_KEY];
    const reasonerSource = readFileSync(join(repository, 'reasoner/distribution/src/index.js'), 'utf8');
    const shaclSource = readFileSync(join(repository, 'shacl/distribution/src/index.js'), 'utf8');
    // The reasoner's fixture pin is not exported: it is read from the resolver's source.
    const reasonerFixturePin = /^const KNOWN_ANSWER_FIXTURE_DIGEST = '(sha256:[0-9a-f]{64})';$/mu.exec(
        reasonerSource,
    )?.[1];
    if (reasonerFixturePin === undefined) {
        throw new Error('the reasoner resolver no longer pins its known-answer fixture as the front reads it');
    }
    const reasonerFixture = readFileSync(join(repository, 'reasoner/distribution/fixtures/known-answer.request.json'));
    const shaclFixture = readFileSync(join(repository, 'shacl/distribution/fixtures/known-answer.request.json'));
    if (
        `sha256:${sha256(reasonerFixture)}` !== reasonerFixturePin ||
        `sha256:${sha256(shaclFixture)}` !== shaclArtifacts.KNOWN_ANSWER_FIXTURE_DIGEST
    ) {
        throw new Error('a committed known-answer fixture does not match its pin');
    }
    // The requests `knownAnswer` writes for the pinned binaries, from the pinned fixtures.
    const reasonerRequest = `${JSON.stringify({
        ...JSON.parse(reasonerFixture.toString('utf8')),
        requiredTool: {
            adapterDigest: reasoner.REASONER_TOOL.adapterDigest,
            calculusDigest: reasoner.REASONER_TOOL.calculusDigest,
            executableDigest: reasonerExpected.sha256,
            name: 'erden-reasoner',
            version: reasoner.TOOL_VERSION,
        },
    })}\n`;
    const shaclRequestValue = JSON.parse(shaclFixture.toString('utf8'));
    shaclRequestValue.requiredTool = {
        name: shacl.TOOL_NAME,
        version: shacl.TOOL_VERSION,
        engineDigest: shacl.SHACL_ENGINE_DIGEST,
        executableDigest: shaclExpected.sha256,
    };
    const shaclRequest = `${JSON.stringify(shaclRequestValue)}\n`;
    function constant(name, fixturePin, request, expected, timeout) {
        return `pub const ${name}: KnownAnswer = KnownAnswer {
    fixture_sha256: ${rustRaw(fixturePin)},
    request: ${rustRaw(request)},
    response_bytes: ${String(expected.responseBytes)},
    response_sha256: ${rustRaw(expected.responseSha256)},
    timeout_milliseconds: ${String(timeout)},
};`;
    }
    return {
        'native-cli/src/generated/known_answers.rs': `${HEADER}
//! The engines' known-answer tests on linux-x64-gnu.

/// One engine's known-answer test, as its resolver runs it for the pinned linux-x64-gnu binary.
pub struct KnownAnswer {
    /// \`sha256:<hex>\` the resolver's fixture (\`fixtures/known-answer.request.json\` of its package) must have.
    pub fixture_sha256: &'static str,
    /// What the resolver writes to the binary's standard input.
    pub request: &'static str,
    /// The pinned answer on standard output: its length and \`sha256:<hex>\`.
    pub response_bytes: usize,
    pub response_sha256: &'static str,
    /// The resolver's spawn timeout.
    pub timeout_milliseconds: u64,
}

/// The reasoner's (reasoner/distribution).
${constant('REASONER_KNOWN_ANSWER', reasonerFixturePin, reasonerRequest, reasonerExpected, spawnTimeout(reasonerSource))}

/// The SHACL engine's (shacl/distribution).
${constant('SHACL_KNOWN_ANSWER', shaclArtifacts.KNOWN_ANSWER_FIXTURE_DIGEST, shaclRequest, shaclExpected, spawnTimeout(shaclSource))}
`,
    };
}
