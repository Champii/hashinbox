# Core concepts

## Why this exists

- Goal: collect and move funds on-chain, with rules (triggers) that act on wallets, such as sweeping deposits or topping up gas.
- For that it needs one consistent balance for each address and asset, good enough for a third party to do accounting on.
- Chains differ, so a node cannot simply be asked for a balance:
  - Bitcoin holds coins (UTXO). EVM chains, Solana and Tron hold account balances.
  - Ethereum/BNB and Solana can give a balance at a final block. Bitcoin has no balance call at all, only coins.
- Only watched wallets are indexed: a block keeps just their legs, so no full copy of the chain is needed.
- So the server reads block by block and keeps legs. That is costly on fast chains like Solana, so a gap below the read line is settled from a balance read wherever the chain has one.
- A customer cares about two moments:
  - **pending**: money is on the way. It is either seen in a block above the confirmed line, or is our own signed payment. Good for fast notifications, but it can still be undone.
  - **confirmed**: at or below the confirmed line, it has happened. A third party can book it: payment done, money arrived.
- The confirmed line is the contract. Accounting may trust everything at or below it. Everything above it is information only.

## Blocks, transactions and legs

- Block -> transactions -> legs:
  - a block holds transactions;
  - a transaction holds legs: one asset moved for one watched address;
  - only legs of watched addresses are kept, and only the transactions and blocks that hold them.
- Leg kinds: received, spent, fee, burned, minted, reward, adjustment.
- An index is one address and one asset. Each mined leg carries the index's running total after it: `total = previous total + amount`.
- Example: A sends 10 USDC to B, both watched, fee paid in ETH:
  ```
  block 100
    tx 0xabc
      A  USDC  spent     -10      total 90
      A  ETH   fee       -0.001   total 0.499
      B  USDC  received  +10      total 10
  ```
- A balance is the total at a leg. History and balance always agree: the legs sum to the balance.
- Adjustment: a leg with no block and no transaction.
  - It sets an index's total to the chain's balance at a confirmed block S: `adjustment = chain balance(S) − stored total(S)`.
  - Written by a settle, when blocks were not read: a new index, an outage, a reconcile. No difference, no leg.
  - It says "the balance changed by this much, history unknown".

## Why not just ask the chain for the balance

- A balance answers "how much", not "what happened": no txid, no sender, no amount per payment. Nothing to notify on or book.
- Nodes disagree: two nodes at different tips, or on different forks, give different balances for the same address. A balance with no block attached cannot be checked against anything.
- It mixes pending and confirmed: the newest balance may include a block a reorg undoes.
- It does not know our own payments in flight: funds already promised to a signed payment still show, so spending them again would pay twice.
- Some chains have no balance call (Bitcoin), or only the latest one (Tron).
- Asking per address does not scale: one block read covers every watched address.
- So a balance read is used only where it is safe: at a confirmed block, to correct a total (settle). Never as the source of history.

## Glossary

- **tip**: the newest block a node reports.
- **confirmed line**: `tip − confirmations`. Blocks at or below it are confirmed (final). Blocks above it are pending.
- **read line**: no block below it is read.
- **index**: a followed asset of one address, or a sent transaction.
- **leg**: one asset moved for one address: received, spent, burned, minted, fee, reward or adjustment.
- **adjustment**: a leg with no block that corrects an index's total.
- **settle**: read the chain's balance at a confirmed block and write one adjustment.
- **jump**: restart an index at the read line, on chains with no balance reads.
- **pending payment**: a send we signed and recorded that is not confirmed yet.
- **node**: one RPC endpoint.
- **route**: the nodes chosen for one RPC method.

## Indexing

- An index moves forward one block at a time, with no gaps. A gap below the read line is never replayed, only settled or jumped.
- A step reads from the lowest next block of any index, else from the last kept block. Blocks are kept up to the tip, so pending ones too.
- Read line:
  - Ethereum/BNB: confirmed line + 1.
  - Solana: a fixed depth below the tip.
  - Bitcoin/Tron: a configured depth below the tip, or none.
- A kept block holds only legs of watched addresses. Every index it applies to advances to it, even if the block holds nothing for that index.
- On Ethereum/BNB/Solana a new index starts below the read line, so its first step settles it.
- Settle at confirmed block S: `adjustment = chain balance(S) − stored total(S)`. Reading goes on from S+1.
- Why it works: the stored total now equals the chain's balance at S. Later legs build on it, so the balance is right even with history missing.
- Jump: restart at the read line, write off the coins still shown as unspent, and forget pending payments.

## Balances

- Mined legs carry running totals. A balance is the total at the right leg, cut at the confirmed line or not. Every balance is null before the index's first block.
- `balance_confirmed`: total at the last mined leg at or below the confirmed line. Safe to book.
- `balance_confirmed_received` / `_sent`: that leg's confirmed sums (USD too, priced when kept). Adjustments count in neither.
- `balance_confirmed_spendable = confirmed − outgoing pending − outgoing mined above the confirmed line`. Sends and triggers spend only this.
- `balance_pending = newest mined total (any block) + all pending legs`. Information only: it can still be undone.

## Crediting another ledger (an e-shop example)

- One wallet per customer (or per order), its key held by us. Its `balance_confirmed_received` is everything ever paid into it, final.
- It only grows:
  - confirmed legs are not undone;
  - spending (a sweep to cold storage) does not lower it, sent is counted apart.
- The e-shop keeps its own number: how much it has already credited for that wallet.
- Syncing is a difference, not a stream of events:
  ```
  received = hashinbox.balance_confirmed_received(wallet, asset)
  credited = eshop.credited(wallet, asset)
  if received > credited:
      eshop.credit(customer, received - credited)   # and credited = received, in one write
  ```
- Safe to repeat: run it on a webhook, on a timer, after an outage. A missed or doubled notification changes nothing; the difference is still right.
- `balance_pending` is for showing "payment on the way", never for crediting.
- Compare per asset: our own top-ups (gas sent in by a trigger) count as received too, so credit only the assets the customer pays in.
- An adjustment is not received: a payment inside an unread gap (an outage) shows only as an adjustment. Check adjustments before trusting the difference as complete.

## Reorgs

- A kept block the chain no longer has is deleted, together with everything above it. Pending history can change. Confirmed history should not.
- Detection: runs must link by parent hash, and the last kept block must still match the chain.
- Walk down: delete one block per step until the chain matches.
- Undone in one write:
  - others' transactions, legs and adjustments are deleted;
  - our payments go back to pending and keep holding their funds.
- Beyond the confirmed line (rare): an index pushed below the read line is settled or jumped again, so its confirmed balance matches the chain again.

## Broadcasting

- The job repeats until the payment is confirmed, meaning indexed at or below the confirmed line. It ends early only when every node refuses it, or when it lands reverted.
- Not the end:
  - mined but still pending, because a reorg can undo it;
  - accepted by a node.
- Once signed and recorded there is no way back:
  - transient errors never end the job;
  - reruns never sign again;
  - new versions come only from a bump, a cancel or a renew.
- **Build:** lock the sender and sign. One write records the pending payment, its legs, the funds check and its index.
- **Send:** once, to every node. Accepted or unsure counts as sent.
- **Watch:** each check reads every version's index. Once a version is too old to read by blocks, it is looked up by hash.
- **Missing** (not found through the confirmed line): resend, later bump the fee, then cancel.
- Outcomes:
  - `final`: a version is confirmed. The payment is done.
  - `reverted`: a version was confirmed but failed, so only its fee was paid.
  - `refused`: every node refused the first send.
  - `cancelled`: a cancel was confirmed, so the payment never happens.
  - `expired` (Solana): every version expired and none could be renewed.
  - `forgotten`: its index was given up, after a jump or on a chain with no lookup by hash.
- End: versions never mined are deleted, which frees their funds and coins. The job keeps the outcome and every txid.

## Legs and pending payments

- A leg belongs to one index. Confirmed totals count only mined legs at or below the confirmed line, and adjustments.
- Pending legs exist only for our own payments. They have no block and no total, and become mined legs when their block is kept.
- A payment is refused at recording if `spendable − amount taken < 0`. That way pending payments never spend the same funds twice.
- Pending payments are deleted at job end, when a bump replaces them, or on expiry. A reorg never deletes them, it only makes them pending again.

## Skipped and pruned blocks

- Skipped means never produced. Pruned means the node no longer serves it. Only a pruned block stops an index.
- Solana skips slots, and blocks still link across the gaps.
- Pruned: a binary search finds the first block the node serves. An unstarted index starts there, and a started one becomes `no_data`.
- Old blocks without legs or transactions are deleted, but the newest one is always kept.

## Networks, nodes and routes

- A node is picked on every call. Correctness never trusts one node.
- Selection order: the healthy node with the highest tip, then stored order, then lagging nodes, then demoted nodes.
- Demotion: 3 failures in a row, or 1 rate limit. It lasts until the node answers, or 10 block times (at least 30 s).
- Turned off, and back on only by hand: refused keys, unknown paths, server errors, plan limits, wrong chain.
- Routes: one method goes round-robin over its nodes. A broadcast reaches every node.
- Disagreeing nodes: runs must link, and a kept position holds only one block.
- Reconcile (Ethereum/BNB/Solana): mined legs above the confirmed line are deleted, and the next step settles the index from the chain's balance.

## Limitations (accepted trade-offs)

- Outage past `max_depth` (Bitcoin, Tron):
  - indexes jump to the read line, so in-flight payments are `forgotten` and their coins freed;
  - a freed coin that was in fact spent is refused by every node at broadcast, so nothing is paid twice;
  - the forgotten payment's history is lost.
- Outage on Solana past the read depth (about 1000 slots, ~7 min):
  - the gap is settled from a balance read: one adjustment leg, the transactions in the gap are never kept;
  - a payment missing only by a node's answer (not by blocks read) ends `expired` and is not renewed, since a node without history answers the same. A human checks it.
- Old wallets on chains without balance reads (Bitcoin, Tron):
  - nothing before the index start is known;
  - spending funds received before it can show a negative balance.
- ETH (BNB) sent by a contract (an internal call):
  - not in the transaction's value or logs, so block reading keeps no leg for it;
  - the balance is off until a balance read settles it with an adjustment.
- Reorg deeper than `confirmations`:
  - not expected: the confirmed line exists for this;
  - Ethereum since the Merge (Sept 2022): reorgs are 1 block, the deepest seen 2 (1406 of 1410 reorgs to Aug 2023 were 1 block). The 7-block beacon chain reorg of 25 May 2022 was before the Merge. No finalized block has ever been reverted. Finality stalled twice (11 and 12 May 2023, ~25 min and ~1 h), with no reorg;
  - BNB: fast finality since June 2023, a block is final within 2 blocks;
  - if it happens anyway: a done send goes pending again and nothing watches it, so its funds stay held.
