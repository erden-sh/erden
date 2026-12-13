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

/**
 * The licenses selected for a component under `policy`. A content-only license (one the policy allows for data
 * only) is selected only for a data-only component: `options.codeIn()` returns why the component is not data-only (no
 * reasons when it is), and a caller that cannot tell passes none, so such a license is refused.
 */
export function selectLicenses(expression, policy, component, options = {}) {
  if (typeof expression !== 'string' || expression.length === 0) {
    throw new Error(`Unlicensed package: ${component}`);
  }
  for (const identifier of licenseIdentifiers(expression)) {
    if (policy.deniedIdentifiers.includes(identifier)) {
      throw new Error(`Denied license ${identifier}: ${component}`);
    }
    if (!policy.allowedIdentifiers.includes(identifier) && !isContentLicense(identifier, policy)) {
      throw new Error(`Unknown license ${identifier}: ${component}`);
    }
  }
  const selected = policy.selections[expression] ??
    (isContentLicense(expression, policy) ? [expression] : undefined);
  if (!Array.isArray(selected) || selected.length === 0) {
    throw new Error(`License expression has no approved selection: ${expression}`);
  }
  const contentOnly = selected.filter((identifier) => isContentOnlyLicense(identifier, policy));
  if (contentOnly.length > 0) {
    const reasons = options.codeIn === undefined ? ['its files were not inspected'] : options.codeIn();
    if (reasons.length > 0) {
      throw new Error(
        `License ${contentOnly.join(', ')} is allowed for data only, and ${component} is not data-only: ` +
          `${reasons.join('; ')}`,
      );
    }
  }
  return selected;
}
