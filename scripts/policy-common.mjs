export function isValidIsoDate(value) {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const [year, month, day] = value.split("-").map(Number);
  const date = new Date(Date.UTC(year, month - 1, day));
  return (
    date.getUTCFullYear() === year &&
    date.getUTCMonth() === month - 1 &&
    date.getUTCDate() === day
  );
}

export function utcToday(now = new Date()) {
  return now.toISOString().slice(0, 10);
}

export function errorMessage(error) {
  return error instanceof Error ? error.message : String(error);
}

export function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/**
 * Validate required/allowed string fields shared by skip allowlists and audit exceptions.
 */
export function validateEntryStringFields(value, fields, prefix) {
  const errors = [];
  const keys = Object.keys(value);
  const missing = fields.filter((field) => !Object.hasOwn(value, field));
  const unknown = keys.filter((field) => !fields.includes(field));
  if (missing.length > 0) {
    errors.push(`${prefix}missing required field(s): ${missing.join(", ")}`);
  }
  if (unknown.length > 0) {
    errors.push(`${prefix}unknown field(s): ${unknown.join(", ")}`);
  }
  for (const field of fields) {
    if (!Object.hasOwn(value, field)) continue;
    if (typeof value[field] !== "string" || value[field].trim().length === 0) {
      errors.push(`${prefix}field \`${field}\` must be a non-empty string`);
    }
  }
  return errors;
}
