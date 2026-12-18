import HeldPrizes from "./HeldPrizes";
import HeldWagers from "./HeldWagers";
import TournamentList from "./TournamentList";

interface TournamentsPageProps {
  onTournamentSelect: (tournamentId: number) => void;
  onCreate: () => void;
}

/** The tournaments, and the way to make a new one. */
export default function TournamentsPage({ onTournamentSelect, onCreate }: TournamentsPageProps) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "1rem" }}>
      <div style={{ display: "flex", justifyContent: "flex-end" }}>
        <button
          className="primary"
          onClick={onCreate}
          style={{ padding: "0.6rem 1.3rem", borderRadius: "8px", fontSize: "13px", fontWeight: 700 }}
        >
          + New tournament
        </button>
      </div>
      <HeldPrizes />
      <HeldWagers />
      <TournamentList onTournamentSelect={onTournamentSelect} />
    </div>
  );
}
