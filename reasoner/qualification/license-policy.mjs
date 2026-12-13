export function licenseIdentifiers(expression) {
  return expression.match(/[A-Za-z0-9][A-Za-z0-9.-]*/gu)
    ?.filter((token) => !['AND', 'OR', 'WITH'].includes(token)) ?? [];
}

/**
 * Whether `identifier` is in the policy's content set (`content.identifiers`, or a full match of one of
 * `content.patterns`): licenses for data, not code, such as CC-BY-4.0 or CC-BY-SA-4.0.
 */
export function isContentLicense(identifier, policy) {
  const content = policy.content;
  if (content === undefined) {
    return false;
  }
  return (content.identifiers ?? []).includes(identifier) ||
    (content.patterns ?? []).some((pattern) => new RegExp(pattern, 'u').test(identifier));
}

/** Whether `identifier` is allowed for data only: in the content set and not among the code licenses. */
export function isContentOnlyLicense(identifier, policy) {
  return isContentLicense(identifier, policy) && !policy.allowedIdentifiers.includes(identifier);
}

/** The tokens of an SPDX license expression: `(`, `)`, `AND`, `OR`, `WITH` and identifiers, or undefined. */
function tokens(expression) {
  const found = [];
  const pattern = /\s*(?:(\()|(\))|([A-Za-z0-9][A-Za-z0-9.+:-]*))/uy;
  let index = 0;
  while (index < expression.length) {
    pattern.lastIndex = index;
    const match = pattern.exec(expression);
    if (match === null) {
      return /^\s*$/u.test(expression.slice(index)) ? found : undefined;
    }
    found.push(match[1] ?? match[2] ?? match[3]);
    index = pattern.lastIndex;
  }
  return found;
}

/**
 * The parsed expression: `{ license, exception? }` leaves under `{ and: [...] }` and `{ or: [...] }`, AND binding
 * tighter than OR, or undefined when it does not parse. Operators are upper case, as SPDX writes them.
 */
export function parseLicenseExpression(expression) {
  const list = tokens(expression);
  if (list === undefined || list.length === 0) {
    return undefined;
  }
  let position = 0;
  const operator = (token) => ['(', ')', 'AND', 'OR', 'WITH'].includes(token);
  function atom() {
    const token = list[position];
    if (token === '(') {
      position += 1;
      const inner = or();
      if (inner === undefined || list[position] !== ')') {
        return undefined;
      }
      position += 1;
      return inner;
    }
    if (token === undefined || operator(token)) {
      return undefined;
    }
    position += 1;
    if (list[position] === 'WITH') {
      const exception = list[position + 1];
      if (exception === undefined || operator(exception)) {
        return undefined;
      }
      position += 2;
      return { license: token, exception };
    }
    return { license: token };
  }
  function sequence(next, word, key) {
    const items = [next()];
    while (items.at(-1) !== undefined && list[position] === word) {
      position += 1;
      items.push(next());
    }
    if (items.includes(undefined)) {
      return undefined;
    }
    return items.length === 1 ? items[0] : { [key]: items };
  }
  const and = () => sequence(atom, 'AND', 'and');
  const or = () => sequence(and, 'OR', 'or');
  const tree = or();
  return tree !== undefined && position === list.length ? tree : undefined;
}

/**
 * Whether `identifier` may appear in an expression only as an alternative that is not selected
 * (`policy.alternativeOnlyIdentifiers`), such as LGPL-2.1-or-later in `MIT OR LGPL-2.1-or-later`.
 */
export function isAlternativeOnlyLicense(identifier, policy) {
  return (policy.alternativeOnlyIdentifiers ?? []).includes(identifier);
}

/** The order of choices: code before content-only, fewer licenses, then `policy.preferredIdentifiers`, then by name. */
function compareChoices(left, right, policy) {
  const preferred = policy.preferredIdentifiers ?? [];
  const rank = (license) => {
    const index = preferred.indexOf(license);
    return index === -1 ? preferred.length : index;
  };
  const ranked = (choice) =>
    [...choice.licenses].sort((a, b) => rank(a) - rank(b) || (a < b ? -1 : a > b ? 1 : 0));
  const key = (choice) => [
    choice.contentOnly ? 1 : 0,
    choice.licenses.length,
    ...ranked(choice).flatMap((license) => [rank(license), license]),
  ];
  const [a, b] = [key(left), key(right)];
  for (let index = 0; index < Math.max(a.length, b.length); index += 1) {
    if (a[index] !== b[index]) {
      return a[index] < b[index] ? -1 : 1;
    }
  }
  return 0;
}

/**
 * Every allowed way to satisfy `node`: `{ licenses, contentOnly }` sets, possibly none, with `reasons` collecting why
 * each leaf that cannot be used was refused. `dataOnly()` lists why the component is not data-only (none when it is).
 */
function choices(node, policy, component, dataOnly, reasons) {
  if (node.or !== undefined) {
    return node.or.flatMap((item) => choices(item, policy, component, dataOnly, reasons));
  }
  if (node.and !== undefined) {
    let combined = [{ licenses: [], contentOnly: false }];
    for (const item of node.and) {
      const options = choices(item, policy, component, dataOnly, reasons);
      combined = combined.flatMap((left) =>
        options.map((right) => ({
          licenses: [...new Set([...left.licenses, ...right.licenses])].sort(),
          contentOnly: left.contentOnly || right.contentOnly,
        }))
      );
    }
    return combined;
  }
  const license = node.license.replace(/\+$/u, '');
  for (const identifier of node.exception === undefined ? [license] : [license, node.exception]) {
    if (policy.deniedIdentifiers.includes(identifier)) {
      reasons.push(`Denied license ${identifier}: ${component}`);
      return [];
    }
  }
  if (node.exception !== undefined && !policy.allowedIdentifiers.includes(node.exception)) {
    reasons.push(`Unknown license exception ${node.exception}: ${component}`);
    return [];
  }
  const selected = node.exception === undefined ? license : `${license} WITH ${node.exception}`;
  if (isAlternativeOnlyLicense(license, policy)) {
    reasons.push(`License ${license} is permitted only as an alternative that is not selected: ${component}`);
    return [];
  }
  if (policy.allowedIdentifiers.includes(license)) {
    return [{ licenses: [selected], contentOnly: false }];
  }
  if (isContentLicense(license, policy)) {
    const problems = dataOnly();
    if (problems.length > 0) {
      reasons.push(
        `License ${license} is allowed for data only, and ${component} is not data-only: ${problems.join('; ')}`,
      );
      return [];
    }
    return [{ licenses: [selected], contentOnly: true }];
  }
  reasons.push(`Unknown license ${license}: ${component}`);
  return [];
}

/**
 * The licenses selected for a component under `policy`. Under a policy with no `content` set (the engines'), the
 * expression must be listed under `selections`, every identifier in it allowed, and it selects what is listed. Under a
 * policy with a `content` set (the release's and the native front's), an expression is parsed and evaluated: OR is
 * satisfied by any allowed branch, AND only when every part is; identifiers in `alternativeOnlyIdentifiers` may appear
 * only in a branch that is not selected; and the selection is the first allowed choice, preferring code licenses over
 * content-only ones, then fewer licenses, then `preferredIdentifiers` in order, then by name. An expression that does
 * not parse (such as Cargo's legacy `MIT/Apache-2.0`) selects what `selections` lists; one that parses and is also
 * listed must select what is listed, or the policy contradicts itself. A content-only license (allowed for data only)
 * is usable only by a data-only component: `options.codeIn()` returns why the component is not data-only (no reasons
 * when it is), and a caller that cannot tell passes none, so such a license is refused.
 */
export function selectLicenses(expression, policy, component, options = {}) {
  if (typeof expression !== 'string' || expression.length === 0) {
    throw new Error(`Unlicensed package: ${component}`);
  }
  let problems;
  const dataOnly = () => {
    problems ??= options.codeIn === undefined ? ['its files were not inspected'] : options.codeIn();
    return problems;
  };
  const listed = policy.selections[expression];
  const tree = policy.content === undefined ? undefined : parseLicenseExpression(expression);
  if (tree === undefined) {
    for (const identifier of licenseIdentifiers(expression)) {
      if (policy.deniedIdentifiers.includes(identifier)) {
        throw new Error(`Denied license ${identifier}: ${component}`);
      }
      if (!policy.allowedIdentifiers.includes(identifier)) {
        throw new Error(`Unknown license ${identifier}: ${component}`);
      }
    }
    if (!Array.isArray(listed) || listed.length === 0) {
      throw new Error(
        policy.content === undefined
          ? `License expression has no approved selection: ${expression}`
          : `License expression does not parse and has no approved selection: ${expression}: ${component}`,
      );
    }
    return listed;
  }
  const reasons = [];
  const allowed = choices(tree, policy, component, dataOnly, reasons).sort((a, b) => compareChoices(a, b, policy));
  if (allowed.length === 0) {
    if (tree.license !== undefined && reasons.length === 1) {
      throw new Error(reasons[0]);
    }
    throw new Error(
      `License expression ${expression} has no allowed choice: ${component} (${[...new Set(reasons)].join('; ')})`,
    );
  }
  const selected = allowed[0].licenses;
  if (listed !== undefined && [...listed].sort().join('\n') !== [...selected].sort().join('\n')) {
    throw new Error(
      `The policy lists ${listed.join(', ')} for ${expression}, and evaluating it selects ${selected.join(', ')}`,
    );
  }
  return listed ?? selected;
}
