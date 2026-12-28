import { useCallback, useEffect, useMemo, useState } from 'react';
import { useParams } from 'react-router-dom';
import { clusterApiUrl, Transaction, type Cluster } from '@solana/web3.js';
import {
    ConnectionProvider,
    WalletProvider,
    useConnection,
    useWallet,
} from '@solana/wallet-adapter-react';
import { WalletModalProvider, WalletMultiButton } from '@solana/wallet-adapter-react-ui';
import '@solana/wallet-adapter-react-ui/styles.css';
import {
    buildFundPrizeTransaction,
    decodeTransaction,
    getSponsoredTournament,
    shortAddress,
    type SponsoredTournament,
} from '../../lib/api/sponsor';
import { formatUsdc } from '../../lib/money';

/** The cluster the tournament program runs on. The endpoint name also tells
 * wallets which network to send on. */
const CLUSTER = ((import.meta.env.VITE_SOLANA_CLUSTER as string | undefined) || 'devnet') as Cluster;

/**
 * The sponsor's page: connect the wallet named as sponsor and approve one
 * transfer of the USDC prize into the tournament's escrow. Any wallet that
 * follows the Solana wallet standard is detected (Jupiter, Phantom, Solflare…).
 */
export default function FundPrizePage() {
    const endpoint = useMemo(() => clusterApiUrl(CLUSTER), []);
    return (
        <ConnectionProvider endpoint={endpoint}>
            <WalletProvider wallets={[]} autoConnect>
                <WalletModalProvider>
                    <FundPrize />
                </WalletModalProvider>
            </WalletProvider>
        </ConnectionProvider>
    );
}

type Phase =
    | { kind: 'idle' }
    | { kind: 'working'; text: string }
    | { kind: 'done'; signature: string }
    | { kind: 'error'; text: string };

function FundPrize() {
    const { id: rawId } = useParams();
    const id = Number(rawId);
    const { connection } = useConnection();
    const { publicKey, sendTransaction } = useWallet();
    const [tournament, setTournament] = useState<SponsoredTournament | null>(null);
    const [loadError, setLoadError] = useState<string | null>(null);
    const [phase, setPhase] = useState<Phase>({ kind: 'idle' });

    const load = useCallback(async () => {
        if (!Number.isSafeInteger(id) || id <= 0) {
            setLoadError('This link has no tournament number.');
            return;
        }
        try {
            setTournament(await getSponsoredTournament(id));
            setLoadError(null);
        } catch {
            setLoadError('That tournament could not be found.');
        }
    }, [id]);
    useEffect(() => {
        void load();
    }, [load]);

    const prize = tournament?.usdc_prize ?? null;
    const sponsor = prize?.sponsor ?? null;
    const connected = publicKey?.toBase58() ?? null;
    const isSponsor = connected !== null && connected === sponsor;

    const fund = async () => {
        if (!publicKey || !prize) return;
        setPhase({ kind: 'working', text: 'Preparing the transfer…' });
        try {
            const { transaction } = await buildFundPrizeTransaction(id, publicKey.toBase58());
            const tx = Transaction.from(decodeTransaction(transaction));
            setPhase({ kind: 'working', text: 'Approve the transfer in your wallet…' });
            const signature = await sendTransaction(tx, connection);
            setPhase({ kind: 'working', text: 'Waiting for the network to confirm…' });
            await waitForConfirmation(connection, signature);
            setPhase({ kind: 'done', signature });
            await load();
        } catch (error) {
            setPhase({ kind: 'error', text: describe(error) });
        }
    };

    return (
        <main className="mp">
            <h1 className="mp-title">Fund a tournament prize</h1>
            {loadError && <p className="mp-lede">{loadError}</p>}
            {!loadError && !tournament && <p className="mp-lede">Loading…</p>}
            {tournament && !prize && (
                <p className="mp-lede">{tournament.name} has no sponsored USDC prize.</p>
            )}
            {tournament && prize && (
                <>
                    <p className="mp-lede">
                        <strong>{tournament.name}</strong>: a prize of{' '}
                        <strong>{formatUsdc(Number(prize.amount))}</strong>, split between the winners and paid to them
                        automatically when the tournament ends.
                    </p>
                    <p>
                        The USDC is held by the tournament, not by XFChess. If the tournament is
                        cancelled, or a prize place goes unclaimed, it comes back to the sponsor
                        wallet. Registration opens once the prize is funded.
                    </p>
                    {CLUSTER === 'devnet' && (
                        <p className="cal-sub">
                            This runs on Solana devnet with test USDC. In Phantom, turn on Testnet Mode
                            under Settings → Developer Settings first.
                        </p>
                    )}

                    {prize.funded ? (
                        <p className="mp-lede">
                            Funded: {formatUsdc(Number(prize.funded_amount))} is held for the winners.
                        </p>
                    ) : (
                        <>
                            <p>
                                Sponsor wallet: <code>{sponsor ? shortAddress(sponsor) : 'not set'}</code>
                            </p>
                            <WalletMultiButton />
                            {connected && !isSponsor && (
                                <p role="alert">
                                    This wallet ({shortAddress(connected)}) is not the sponsor. Connect{' '}
                                    {sponsor ? shortAddress(sponsor) : 'the sponsor wallet'} instead.
                                </p>
                            )}
                            {isSponsor && (
                                <button
                                    type="button"
                                    className="btn-primary"
                                    onClick={fund}
                                    disabled={phase.kind === 'working'}
                                >
                                    Fund {formatUsdc(Number(prize.amount))}
                                </button>
                            )}
                        </>
                    )}

                    {phase.kind === 'working' && <p>{phase.text}</p>}
                    {phase.kind === 'error' && <p role="alert">{phase.text}</p>}
                    {phase.kind === 'done' && (
                        <p>
                            Done. Transaction{' '}
                            <a
                                href={`https://explorer.solana.com/tx/${phase.signature}${CLUSTER === 'mainnet-beta' ? '' : `?cluster=${CLUSTER}`}`}
                                target="_blank"
                                rel="noreferrer"
                            >
                                {shortAddress(phase.signature)}
                            </a>
                            .
                        </p>
                    )}
                </>
            )}
        </main>
    );
}

/** Polls until the transaction is confirmed, fails, or a minute passes. */
async function waitForConfirmation(
    connection: ReturnType<typeof useConnection>['connection'],
    signature: string,
): Promise<void> {
    for (let attempt = 0; attempt < 30; attempt++) {
        const { value } = await connection.getSignatureStatuses([signature]);
        const status = value[0];
        if (status?.err) throw new Error('The network rejected the transfer.');
        if (status?.confirmationStatus === 'confirmed' || status?.confirmationStatus === 'finalized') {
            return;
        }
        await new Promise((resolve) => setTimeout(resolve, 2000));
    }
    throw new Error('The transfer was sent but not confirmed within a minute. Check your wallet.');
}

function describe(error: unknown): string {
    if (error instanceof Error) {
        if (/reject|denied|cancel/i.test(error.message)) return 'You cancelled the transfer in your wallet.';
        return error.message;
    }
    return 'Something went wrong. Try again.';
}
