import { z } from 'zod';
import { projectSchema, sessionSchema, settingsSchema, SCHEMA_VERSION, type Project, type Session, type Settings } from './projects-schema';
import { ProjectContractError, MAX_PROJECT_BYTES, utf8Bytes } from './projects-error';

// `supported` is the newest version of this document kind: settings stay at 1
// while projects and sessions are at `SCHEMA_VERSION`.
function document<T>(schema: z.ZodType<T>, value: unknown, supported: number): T {
  if (typeof value === 'object' && value !== null && 'schemaVersion' in value) {
    const version = value.schemaVersion;
    if (typeof version === 'number' && Number.isSafeInteger(version) && version > supported) throw new ProjectContractError('unsupported_schema');
  }
  const parsed = schema.safeParse(value);
  if (!parsed.success) throw new ProjectContractError(parsed.error.issues.some(issue => issue.message === 'payload_limit') ? 'payload_limit' : 'invalid_document');
  if (utf8Bytes(JSON.stringify(parsed.data)) > MAX_PROJECT_BYTES) throw new ProjectContractError('payload_limit');
  return parsed.data;
}
function json(text: string): unknown {
  if (utf8Bytes(text) > MAX_PROJECT_BYTES) throw new ProjectContractError('payload_limit');
  try {
    const value: unknown = JSON.parse(text);
    // JSON.parse otherwise discards repeated properties before Zod can see them.
    const tokens = text.match(/"(?:\\[\s\S]|[^"\\])*"|[{}[\]:,]/g) ?? [];
    const stack: (Set<string> | null)[] = [];
    for (let i = 0; i < tokens.length; i++) {
      const token = tokens[i];
      if (token === '{' || token === '[') {
        stack.push(token === '{' ? new Set() : null);
        if (stack.length >= 128) throw new ProjectContractError('invalid_document');
      } else if (token === '}' || token === ']') stack.pop();
      else if (token.startsWith('"') && tokens[i + 1] === ':') {
        const keys = stack.at(-1);
        const key: unknown = JSON.parse(token);
        if (typeof key !== 'string' || !keys || keys.has(key)) throw new ProjectContractError('invalid_document');
        keys.add(key);
      }
    }
    return value;
  } catch (error) {
    if (error instanceof SyntaxError) throw new ProjectContractError('invalid_document');
    throw error;
  }
}
/** Brings a version 1 document to the current version in memory, like the backend does. */
export function parseProject(value: unknown): Project {
  const project = document(projectSchema, value, SCHEMA_VERSION);
  if (project.schemaVersion !== 1) return project;
  // Version 1 always held a preset, copied from the screen when the project was made, and never
  // recorded whether the person saved one. Revision 0 means nothing was ever saved or renamed,
  // so that copy is not a saved preset.
  return { ...project, schemaVersion: SCHEMA_VERSION, preset: project.revision === 0 ? null : project.preset };
}
export function parseSession(value: unknown): Session {
  const session = document(sessionSchema, value, SCHEMA_VERSION);
  return session.schemaVersion === 1 ? { ...session, schemaVersion: SCHEMA_VERSION } : session;
}
export const parseSettings = (value: unknown): Settings => document(settingsSchema, value, 1);
export const parseProjectJson = (text: string): Project => parseProject(json(text));
export const parseSessionJson = (text: string): Session => parseSession(json(text));
export const parseSettingsJson = (text: string): Settings => parseSettings(json(text));
export const serializeProject = (value: Project): string => JSON.stringify(parseProject(value));
export const serializeSession = (value: Session): string => JSON.stringify(parseSession(value));
export const serializeSettings = (value: Settings): string => JSON.stringify(parseSettings(value));
