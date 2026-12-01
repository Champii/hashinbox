import Alert from '@mui/material/Alert';
import Box from '@mui/material/Box';
import Button from '@mui/material/Button';
import Dialog from '@mui/material/Dialog';
import DialogActions from '@mui/material/DialogActions';
import DialogContent from '@mui/material/DialogContent';
import DialogContentText from '@mui/material/DialogContentText';
import DialogTitle from '@mui/material/DialogTitle';
import TextField from '@mui/material/TextField';
import { useState, type SubmitEvent } from 'react';
import { Reason } from '@hashinbox/client';
import { useTotp } from '@/store/totp';

/** The two-factor code a call asks for (see `useTotp`); cancel ends that call. */
export function TotpDialog() {
  const asked = useTotp((s) => s.asked);
  const [code, setCode] = useState('');
  const answer = (value: string | undefined) => {
    setCode('');
    asked?.answer(value);
  };
  return (
    <Dialog open={asked !== null} onClose={() => answer(undefined)} fullWidth maxWidth="xs">
      <Box
        component="form"
        onSubmit={(event: SubmitEvent<HTMLFormElement>) => {
          event.preventDefault();
          answer(code.trim());
        }}
      >
        <DialogTitle variant="h3">Two-factor code</DialogTitle>
        <DialogContent>
          <DialogContentText sx={{ fontSize: 13, mb: 2 }}>
            Enter the 6-digit code your authenticator app shows.
          </DialogContentText>
          <TextField
            label="Code"
            value={code}
            onChange={(e) => setCode(e.target.value)}
            autoComplete="one-time-code"
            slotProps={{ htmlInput: { inputMode: 'numeric', pattern: '[0-9]{6}', maxLength: 6 } }}
            autoFocus
            required
          />
          {asked?.error.reason === Reason.WrongCredentials && (
            <Alert severity="error" sx={{ mt: 2 }}>
              The code is wrong.
            </Alert>
          )}
        </DialogContent>
        <DialogActions>
          <Button color="inherit" onClick={() => answer(undefined)}>
            Cancel
          </Button>
          <Button type="submit" variant="contained">
            Verify
          </Button>
        </DialogActions>
      </Box>
    </Dialog>
  );
}
