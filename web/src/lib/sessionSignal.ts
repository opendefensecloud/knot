/**
 * How code outside React (apiFetch, the collab providers) says that the
 * session may have ended. SessionProvider listens and asks the server: a
 * suspicion alone never signs anyone out.
 */

const listeners = new Set<() => void>();

export function suspectSessionEnded(): void {
  listeners.forEach((listener) => listener());
}

/** Returns the function that stops listening. */
export function onSessionSuspected(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
