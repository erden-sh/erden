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

function compareChoices(left, right) {
  const key = (choice) => [choice.contentOnly ? 1 : 0, choice.licenses.length, choice.licenses.join('\n')];
  const [a, b] = [key(left), key(right)];
  for (let index = 0; index < a.length; index += 1) {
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
 * The licenses selected for a component under `policy`. An expression the policy lists under `selections` selects what
 * it lists, after every identifier in it is checked (the only rule of a policy with no `content` set). Under a policy
 * with a `content` set, any other expression is evaluated: OR is satisfied by any allowed branch, AND only when every
 * part is, and the selection is the first allowed choice, preferring code licenses over content-only ones, then fewer
 * licenses, then the lowest by name. A content-only license (allowed for data only) is usable only by a data-only
 * component: `options.codeIn()` returns why the component is not data-only (no reasons when it is), and a caller that
 * cannot tell passes none, so such a license is refused.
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
  if (listed !== undefined || policy.content === undefined) {
    for (const identifier of licenseIdentifiers(expression)) {
      if (policy.deniedIdentifiers.includes(identifier)) {
        throw new Error(`Denied license ${identifier}: ${component}`);
      }
      if (!policy.allowedIdentifiers.includes(identifier)) {
        throw new Error(`Unknown license ${identifier}: ${component}`);
      }
    }
    if (!Array.isArray(listed) || listed.length === 0) {
      throw new Error(`License expression has no approved selection: ${expression}`);
    }
    return listed;
  }
  const tree = parseLicenseExpression(expression);
  if (tree === undefined) {
    throw new Error(`License expression does not parse: ${expression}: ${component}`);
  }
  const reasons = [];
  const allowed = choices(tree, policy, component, dataOnly, reasons).sort(compareChoices);
  if (allowed.length === 0) {
    if (tree.license !== undefined && reasons.length === 1) {
      throw new Error(reasons[0]);
    }
    throw new Error(
      `License expression ${expression} has no allowed choice: ${component} (${[...new Set(reasons)].join('; ')})`,
    );
  }
  return allowed[0].licenses;
}
