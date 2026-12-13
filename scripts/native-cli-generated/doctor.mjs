// native-cli/src/generated/doctor.rs: the healthy `erden doctor` report on linux-x64-gnu, from the CLI's own renderers.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const RUNTIME_KEY = 'linux:x64:glibc';

export async function render({ repository, load, rustRaw, HEADER }) {
    const project = await load('packages/project/dist/index.js');
    const reasoner = await load('reasoner/distribution/src/index.js');
    const shacl = await load('shacl/distribution/src/index.js');
    const reasonerExpected = reasoner.QUALIFIED_REASONER_ARTIFACTS[RUNTIME_KEY];
    const shaclExpected = shacl.QUALIFIED_SHACL_ARTIFACTS[RUNTIME_KEY];
    function packageFiles(directory) {
        return {
            manifest: JSON.parse(readFileSync(join(repository, directory, 'package.json'), 'utf8')),
            metadata: JSON.parse(readFileSync(join(repository, directory, 'metadata.json'), 'utf8')),
        };
    }
    // The report `runDoctor` builds from the inspections of the pinned packages (src/generated/engines.rs holds the
    // front to their package.json and metadata.json), with both known answers passed.
    const reasonerPackage = packageFiles('reasoner/linux-x64-gnu');
    const shaclPackage = packageFiles('shacl/linux-x64-gnu');
    const report = project.decodeDoctorReport({
        schema: project.DOCTOR_REPORT_VERSION,
        node: {
            requiredVersion: project.REQUIRED_NODE_VERSION,
            runtimeVersion: project.REQUIRED_NODE_VERSION,
            status: 'passed',
        },
        reasoner: {
            runtime: { platform: 'linux', arch: 'x64', libc: 'glibc' },
            availability: 'available',
            expectedPlatformPackage: reasonerExpected.packageName,
            actualPlatformPackage: reasonerPackage.manifest.name,
            packageVersion: reasonerPackage.manifest.version,
            toolVersion: reasonerPackage.metadata.tool.version,
            size: reasonerExpected.bytes,
            digest: reasonerExpected.sha256,
            target: reasonerPackage.metadata.target,
            requiredTool: {
                name: reasonerPackage.metadata.tool.name,
                version: reasonerPackage.metadata.tool.version,
                executableDigest: reasonerExpected.sha256,
                adapterDigest: reasonerPackage.metadata.tool.adapterDigest,
                calculusDigest: reasonerPackage.metadata.tool.calculusDigest,
            },
            failureCode: null,
            supportedPlatforms: null,
            selfTest: { status: 'passed', failureCode: null },
        },
        shaclEngine: {
            availability: 'available',
            expectedPlatformPackage: shaclExpected.packageName,
            actualPlatformPackage: shaclPackage.manifest.name,
            packageVersion: shaclPackage.manifest.version,
            toolVersion: shacl.TOOL_VERSION,
            size: shaclExpected.bytes,
            digest: shaclExpected.sha256,
            target: shaclPackage.metadata.target,
            tool: {
                name: shacl.TOOL_NAME,
                version: shacl.TOOL_VERSION,
                engineDigest: shacl.SHACL_ENGINE_DIGEST,
                executableDigest: shaclExpected.sha256,
            },
            failureCode: null,
            supportedPlatforms: null,
            selfTest: { status: 'passed', failureCode: null },
        },
        outcome: 'passed',
    });
    return {
        'native-cli/src/generated/doctor.rs': `${HEADER}
//! The healthy doctor report on linux-x64-gnu.

/// \`REQUIRED_NODE_VERSION\` of packages/project/src/doctor/report.ts.
pub const REQUIRED_NODE_VERSION: &str = ${rustRaw(project.REQUIRED_NODE_VERSION)};

/// \`renderDoctorReport\` of the healthy report: the required Node.js, both pinned engines available and passing.
pub const HEALTHY_TEXT: &str = ${rustRaw(project.renderDoctorReport(report))};

/// \`encodeDoctorReport\` of the same report.
pub const HEALTHY_JSON: &str = ${rustRaw(project.encodeDoctorReport(report))};
`,
    };
}
