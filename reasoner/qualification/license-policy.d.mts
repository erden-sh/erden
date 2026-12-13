export interface LicensePolicy {
  readonly allowedIdentifiers: ReadonlyArray<string>;
  readonly deniedIdentifiers: ReadonlyArray<string>;
  readonly selections: Readonly<Record<string, ReadonlyArray<string>>>;
  /** Licenses for content (data, not code); one not also in allowedIdentifiers is allowed for data-only components. */
  readonly content?: { readonly identifiers?: ReadonlyArray<string>; readonly patterns?: ReadonlyArray<string> };
}

export type LicenseExpressionNode =
  | { readonly license: string; readonly exception?: string }
  | { readonly and: ReadonlyArray<LicenseExpressionNode> }
  | { readonly or: ReadonlyArray<LicenseExpressionNode> };

export declare const licenseIdentifiers: (expression: string) => ReadonlyArray<string>;
export declare const selectLicenses: (
  expression: unknown,
  policy: LicensePolicy,
  component: string,
  options?: { readonly codeIn?: () => ReadonlyArray<string> },
) => ReadonlyArray<string>;
export declare const isContentLicense: (identifier: string, policy: LicensePolicy) => boolean;
export declare const isContentOnlyLicense: (identifier: string, policy: LicensePolicy) => boolean;
export declare const parseLicenseExpression: (expression: string) => LicenseExpressionNode | undefined;
