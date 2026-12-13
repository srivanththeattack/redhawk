export default function App() {
  return (
    <div
      style={{
        minHeight: '100vh',
        margin: 0,
        padding: '48px',
        background: '#0b0b0c',
        color: '#d6d6d6',
        fontFamily: 'Consolas, monospace',
        lineHeight: 1.6,
      }}
    >
      <h1 style={{ color: '#e03b3b', margin: 0 }}>RedHawk</h1>
      <p style={{ color: '#8a8a8a' }}>
        The Electron interface has been retired. RedHawk is a terminal application.
      </p>
      <pre
        style={{
          padding: '16px',
          border: '1px solid #2a2a2e',
          background: '#111113',
          color: '#d6d6d6',
          overflowX: 'auto',
        }}
      >{`cd tui
./install.ps1        # Windows
./install.sh         # macOS / Linux

redhawk             # interactive TUI
redhawk --help      # subcommands`}</pre>
      <p style={{ color: '#8a8a8a' }}>
        Panels: Recon, Scan, Payload, Exfil, C2. No team mode, no split panes, no
        themes, no kill-chain bar.
      </p>
    </div>
  );
}
