import { Link } from 'react-router-dom';
import { SeoHead } from '../../components/SeoHead';
import { PAGE_METADATA } from '../../lib/seo/metadata';

const INSTRUCTIONS_URL = 'https://github.com/trilltino/XFChess/blob/main/INSTALLATION.md';
const FAUCET_URL = 'https://faucet.circle.com';

type Section = { title: string; body: React.ReactNode[] };

const SECTIONS: Section[] = [
    {
        title: 'Install',
        body: [
            <>
                Download XFChess for Windows, macOS, Linux, Chrome OS or Android from the <Link to="/play">Play</Link> page and open it. Games against the computer and free games online need no account or wallet.
            </>,
            <>
                If your computer warns you about the download, the{' '}
                <a href={INSTRUCTIONS_URL} target="_blank" rel="noopener noreferrer">install instructions</a> show what to do.
            </>,
        ],
    },
    {
        title: 'Move the pieces',
        body: [
            'Click a piece, then click the square you want to move it to. Right-click to put it back.',
            'Scroll to zoom. Hold the middle mouse button and drag to turn the board. R resets the view, F flips the board, and Esc pauses or takes you back to the menu.',
        ],
    },
    {
        title: 'Play the computer',
        body: [
            'Choose Play Against a Computer. Pick the engine, your colour (White, Black or Random), how strongly it plays and the time control, then start the game.',
            'Against the computer you can press U to take back your last move.',
        ],
    },
    {
        title: 'Play a friend',
        body: [
            'Choose Play Online, then Multiplayer. Free games need no wallet.',
            'Create Lobby opens a game that anyone can join. Join Lobby lists the games waiting for an opponent, and Spectator lets you watch games being played.',
            'For a private game, choose Direct Connection, then Host a Game, and send your friend the ID it shows. Your friend pastes it under Join and presses Connect.',
        ],
    },
    {
        title: 'Play for test USDC',
        body: [
            'Choose Play Online, then Solana Multiplayer, and connect a wallet: Phantom, Solflare, or Continue with Google.',
            'The first time, you set up a profile: a chess handle, your country, your date of birth and an email address. You must be 18 or over. Your wallet approves one transaction to create the profile.',
            'Create a game with your devnet test USDC amount and time control, or join one from the open games. When your opponent has joined, the host clicks Host Game to start. Your wallet asks you to approve each step that moves USDC. XFChess pays the network costs.',
            <>
                Out of test USDC? Click your wallet address at the top of the menu to copy it, choose Solana Devnet and paste it into{' '}
                <a href={FAUCET_URL} target="_blank" rel="noopener noreferrer">faucet.circle.com</a>, and come back to play.
            </>,
        ],
    },
    {
        title: 'Finish a game',
        body: [
            'Checkmate, stalemate, repetition and running out of time end the game on their own. During a game you can resign, or offer a draw for your opponent to accept or decline.',
            'In a game using test USDC, the result settles on Solana and the winner receives the devnet tokens in their wallet. Some games are checked for fair play first, which can delay settlement.',
        ],
    },
    {
        title: 'More',
        body: [
            'Friends keeps your friends and invitations. Extras lets you replay a saved game from a PGN file and check for a newer version of XFChess.',
            'XFChess runs on Solana devnet, so these games use free test USDC with no cash value.',
        ],
    },
];

export function HowToPlay() {
    return (
        <main className="mp">
            <SeoHead meta={PAGE_METADATA.howToPlay} />
            <div className="mp-eyebrow">How to play</div>
            <h1 className="mp-title">From download to your first game</h1>
            <p className="mp-lede">
                Install XFChess, learn the controls, and play the computer, a friend, or a game for test USDC.
            </p>
            <div className="mp-rows">
                {SECTIONS.map(({ title, body }) => (
                    <div className="mp-row" key={title}>
                        <div className="mp-row-k">{title}</div>
                        <div>
                            {body.map((text, i) => (
                                <p className="mp-row-v" key={i}>{text}</p>
                            ))}
                        </div>
                    </div>
                ))}
            </div>
        </main>
    );
}

export default HowToPlay;
