// @ts-nocheck
export interface Repo<T, K extends keyof T = keyof T> extends Base, Disposable {
  get(id: K): T;
}

export abstract class Store<T> extends Base<T> implements Repo<T>, Iterable<T> {
  find<R>(fn: (x: T) => R): R[] {
    return [];
  }
}

export type Pair<A, B> = [A, B];

export const enum Color {
  Red,
  Green,
}

namespace Util {
  export const id = <T,>(x: T) => x;
}

declare module 'virtual:config' {}

const s = useState<string | null>(null);
