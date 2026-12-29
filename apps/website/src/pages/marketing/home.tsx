import mainMenu from '../../assets/home/main-menu.jpg';
import board3d from '../../assets/home/board-3d.jpg';
import wagerLobby from '../../assets/home/wager-lobby.jpg';
import walletSignIn from '../../assets/home/wallet-sign-in.jpg';
import signMessage from '../../assets/home/sign-message.jpg';
import boardMidgame from '../../assets/home/board-midgame.jpg';
import xfchessTitleLogo from '../../assets/xfchess-title-logo.png';
import { SeoHead } from '../../components/SeoHead';
import { SignupForm } from '../../components/SignupForm';
import { VideoGameSchema } from '../../components/StructuredData';
import { PAGE_METADATA } from '../../lib/seo/metadata';

interface Showcase {
    title: string;
    text: string;
    image: string;
    alt: string;
}

// One section per screenshot, image and text alternating sides.
const SHOWCASE: Showcase[] = [
    {
        title: 'Play Your Way',
        text: 'Play the computer, play online, or challenge a friend, all from one menu.',
        image: mainMenu,
        alt: 'XFChess main menu beside a 3D chess board',
    },
    {
        title: '2D or 3D',
        text: 'Toggle seamlessly between a classic 2D board and an immersive 3D view mid-match.',
        image: board3d,
        alt: '3D chess board at the start of a game',
    },
    {
        title: 'Play for Devnet Test USDC',
        text: 'Play casual games or challenge another player with devnet test USDC. It is free to use and has no cash value.',
        image: wagerLobby,
        alt: 'Solana devnet test USDC lobby with amount and time controls',
    },
    {
        title: 'Sign In Your Way',
        text: 'Continue with Google, or connect a Phantom or Solflare wallet.',
        image: walletSignIn,
        alt: 'Wallet sign-in window with Google, Phantom and Solflare',
    },
    {
        title: 'Free to Sign In',
        text: 'Signing in is a message, not a transaction, so it never costs a fee.',
        image: signMessage,
        alt: 'Sign-in message prompt that costs no fees',
    },
    {
        title: 'Open Source',
        text: 'The game, wallet app and Solana program are public under AGPL-3.0, so you can read the code that handles your money. Only our cheat detection is private.',
        image: boardMidgame,
        alt: '3D chess board in the middlegame',
    },
];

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

            {SHOWCASE.map((item, i) => (
                <section key={item.title} className="fullscreen-section home-showcase">
                    <div className={`section-content home-showcase-row${i % 2 ? ' reverse' : ''}`}>
                        <div className="home-showcase-text">
                            <h2 className="feature-title">{item.title}</h2>
                            <p className="feature-desc">{item.text}</p>
                        </div>
                        <div className="home-showcase-media">
                            <img src={item.image} alt={item.alt} className="home-feature-image" loading="lazy" />
                        </div>
                    </div>
                </section>
            ))}

            <section className="signup-section" id="signup">
                <div className="section-content">
                    <h2 className="feature-title">Sign up</h2>
                    <SignupForm />
                </div>
            </section>

        </main>
    );
}
