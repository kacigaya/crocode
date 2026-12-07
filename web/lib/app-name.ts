export function defaultAppName(account: string) {
  return `CroCode Bot ${account}`.slice(0, 34).trimEnd();
}
