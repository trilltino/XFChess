import TabbedPage from "./common/TabbedPage";
import PlayerList from "./PlayerList";
import KycStatus from "./KycStatus";

/** The player directory, and a player's identity (KYC) status. */
export default function PlayersPage() {
  return (
    <TabbedPage
      tabs={[
        { id: "directory", label: "Directory", render: () => <PlayerList /> },
        { id: "identity", label: "Identity (KYC)", render: () => <KycStatus /> },
      ]}
    />
  );
}
