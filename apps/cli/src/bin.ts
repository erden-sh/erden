#!/usr/bin/env node

// The CLI run from source (or a package built from it): the same command, inside the same session, as the release's
// single executable (sea.ts).
import { nodeCommandEntry, runCommand } from './sea.js';

process.exitCode = await runCommand(process.argv.slice(2), nodeCommandEntry());
