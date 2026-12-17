import highFidelityChess from '../../assets/high-fidelity-chess.png';
import wageredPvpSpectator from '../../assets/wagered-pvp-spectator.png';
import tournamentsBoard from '../../assets/tournaments-board.png';
import xfchessTitleLogo from '../../assets/xfchess-title-logo.png';
import { SeoHead } from '../../components/SeoHead';
import { SignupForm } from '../../components/SignupForm';
import { VideoGameSchema } from '../../components/StructuredData';
import { PAGE_METADATA } from '../../lib/seo/metadata';

export function Home() {

    return (
        <main className="home-root">
            <SeoHead meta={PAGE_METADATA.home} />
            <VideoGameSchema />

            <section className="home-hero">
            <h1 className="home-hero-title">
                <img src={xfchessTitleLogo} alt="XFChess — Competitive Chess Server" className="home-hero-title-img" />
            </h1>
        </section>

            <section className="fullscreen-section">
                <div className="section-content" style={{ display: 'flex', alignItems: 'center', gap: '60px' }}>
                    <div style={{ flex: '1' }}>
                        <h2 className="feature-title">Stake Your Rating</h2>
                        <p className="feature-desc">
                            Play casual games, or back your rating in 1v1s wagered with Solana devnet test SOL.
                        </p>
                    </div>
                    <div style={{ flex: '1', display: 'flex', justifyContent: 'flex-end' }}>
                        <img src={wageredPvpSpectator} alt="Live wagered chess match" className="home-feature-image" />
                    </div>
                </div>
            </section>

            <section className="fullscreen-section">
                <div className="section-content" style={{ display: 'flex', flexDirection: 'row-reverse', alignItems: 'center', gap: '60px' }}>
                    <div style={{ flex: '1' }}>
                        <h2 className="feature-title">2D or 3D</h2>
                        <p className="feature-desc">
                            Toggle seamlessly between a classic 2D board and an immersive 3D view mid-match.
                        </p>
                    </div>
                    <div style={{ flex: '1', display: 'flex', justifyContent: 'flex-start' }}>
                        <img src={highFidelityChess} alt="High-fidelity 3D chess board" className="home-feature-image" />
                    </div>
                </div>
            </section>

            <section className="fullscreen-section">
                <div className="section-content" style={{ display: 'flex', alignItems: 'center', gap: '60px' }}>
                    <div style={{ flex: '1' }}>
                        <h2 className="feature-title">Open Source</h2>
                        <p className="feature-desc">
                            The game, wallet app and Solana program are public under AGPL-3.0, so you can read the code that handles your money. Only our cheat detection is private.
                        </p>
                    </div>
                    <div style={{ flex: '1', display: 'flex', justifyContent: 'flex-end' }}>
                        <img src={tournamentsBoard} alt="Tournament chess board" className="home-feature-image" />
                    </div>
                </div>
            </section>

            <section className="signup-section" id="signup">
                <div className="section-content">
                    <h2 className="feature-title">Sign up</h2>
                    <SignupForm />
                </div>
            </section>

        </main>
    );
}
