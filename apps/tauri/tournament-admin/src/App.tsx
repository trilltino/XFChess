import { useState } from "react";
import { AuthProvider, useAuth } from "./hooks/useAuth";
import TokenAuth from "./components/TokenAuth";
import Layout from "./components/common/Layout";
import TitleBar from "./components/common/TitleBar";
import TournamentsPage from "./components/tournaments/TournamentsPage";
import CreateTournament from "./components/tournaments/CreateTournament";
import TournamentDetail from "./components/tournaments/TournamentDetail";
import OfflineTournamentAdmin from "./components/tournaments/OfflineTournamentAdmin";
import GameExplorer from "./components/GameExplorer";
import PlayersPage from "./components/PlayersPage";
import MatchManagement from "./components/MatchManagement";
import Moderation from "./components/Moderation";
import Dashboard from "./components/Dashboard";
import ServerPage from "./components/ServerPage";
import Treasury from "./components/Treasury";
import Puzzles from "./components/Puzzles";
import Settings from "./components/Settings";
import TransactionDebugger from "./components/TransactionDebugger";
import type { Page } from "./config/navigation";

function AppContent() {
  const { authState, loading } = useAuth();
  const [currentPage, setCurrentPage] = useState<Page>("tournaments");
  const [selectedTournamentId, setSelectedTournamentId] = useState<number | null>(null);

  if (loading) {
    return (
      <AppShell>
        <div style={{
          display: "flex",
          justifyContent: "center",
          alignItems: "center",
          height: "100%",
          backgroundColor: "var(--bg)",
          color: "var(--text-dim)",
        }}>
          Loading...
        </div>
      </AppShell>
    );
  }

  if (!authState.authenticated) {
    return (
      <AppShell>
        <TokenAuth />
      </AppShell>
    );
  }

  // Opens a tournament's detail page: from the list, or straight after creating or
  // duplicating one, so the next-step panel can say what to do.
  const openTournament = (tournamentId: number) => {
    setSelectedTournamentId(tournamentId);
    setCurrentPage("detail");
  };

  const handleBack = () => {
    setCurrentPage("tournaments");
    setSelectedTournamentId(null);
  };


  const renderPage = () => {
    switch (currentPage) {
      case "tournaments":
        return <TournamentsPage onTournamentSelect={openTournament} onCreate={() => setCurrentPage("create")} />;
      case "create":
        return (
          <CreateTournament
            onTournamentCreated={openTournament}
            onCancel={handleBack}
          />
        );
      case "detail":
        return selectedTournamentId ? (
          <TournamentDetail
            tournamentId={selectedTournamentId}
            onBack={handleBack}
            onOpenTournament={openTournament}
          />
        ) : null;
      case "offline":
        return <OfflineTournamentAdmin />;
      case "dashboard":
        return <Dashboard onOpenDisputes={() => setCurrentPage("moderation")} />;
      case "live-games":
        return <MatchManagement />;
      case "explorer":
        return <GameExplorer />;
      case "players":
        return <PlayersPage />;
      case "moderation":
        return <Moderation />;
      case "server":
        return <ServerPage />;
      case "treasury":
        return <Treasury />;
      case "puzzles":
        return <Puzzles />;
      case "tx-debug":
        return <TransactionDebugger />;
      case "settings":
        return <Settings />;
      default:
        return null;
    }
  };

  return (
    <AppShell>
      <Layout currentPage={currentPage} onPageChange={setCurrentPage}>
        {renderPage()}
      </Layout>
    </AppShell>
  );
}

function AppShell({ children }: { children: React.ReactNode }) {
  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      <TitleBar />
      <div style={{ flex: 1, minHeight: 0, overflow: "auto" }}>{children}</div>
    </div>
  );
}

export default function App() {
  return (
    <AuthProvider>
      <AppContent />
    </AuthProvider>
  );
}
