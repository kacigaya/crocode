export function defaultAppName(account: string) {
  return `CroCode ${account}`.slice(0, 34).trimEnd();
}
