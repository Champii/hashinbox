// The two-factor code the server asked for (`totp_required`), while it is
// asked: `api`'s store calls `askTotp`; the login page, or `TotpDialog`
// elsewhere, shows it and answers.
import { create } from 'zustand';
import type { ApiError } from '@hashinbox/client';

export interface Asked {
  /** The 401 that asks: `totp_required`, or `wrong_credentials` for a wrong code. */
  error: ApiError;
  /** The code; `undefined`: cancelled. */
  answer: (code: string | undefined) => void;
}

export const useTotp = create<{ asked: Asked | null }>()(() => ({ asked: null }));

/** Asks for a code until it is answered. */
export function askTotp(error: ApiError): Promise<string | undefined> {
  return new Promise((resolve) => {
    const answer = (code: string | undefined) => {
      useTotp.setState({ asked: null });
      resolve(code);
    };
    useTotp.setState({ asked: { error, answer } });
  });
}
