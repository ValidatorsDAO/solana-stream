import type { ShredsRequest } from './subscribe-shreds'

/**
 * Ergonomic server-side filter shorthand accepted by both `subscribeShreds` (gRPC)
 * and `subscribeShredsQuic` (QUIC).
 */
export interface ShredsFilterShorthand {
  /**
   * Exclude consensus `Vote1111...` transactions on the server (`vote: false`).
   * Passing `false` leaves `vote` unset so both non-vote and vote transactions are allowed
   * (on `subscribeShredsQuic`, passing `{ excludeVotes: false }` disables the server's default
   * vote stripping and streams all transactions).
   */
  excludeVotes?: boolean
  /**
   * Explicit protobuf `SubscribeRequestFilterTransactions.vote` value (`false` = non-vote only,
   * `true` = consensus vote transactions only). Takes precedence over `excludeVotes` when set.
   */
  vote?: boolean
  /** Match transactions touching ANY listed base58 address (`OR`). */
  accountInclude?: string[]
  /** Drop transactions touching ANY listed base58 address (`NOT`). */
  accountExclude?: string[]
  /** Require transactions to touch EVERY listed base58 address (`AND`). */
  accountRequired?: string[]
  /** Match a single base58 transaction signature. */
  signature?: string
  /** Match static watched account addresses via `accounts.default.account`. */
  accounts?: string[]
}

/** Either a concise `ShredsFilterShorthand` or a full `ShredsRequest`. */
export type ShredsFilterInput = ShredsRequest | ShredsFilterShorthand

const isRawShredsRequest = (input: ShredsFilterInput): input is ShredsRequest => {
  const candidate = input as Record<string, unknown>
  if (
    'excludeVotes' in candidate ||
    'vote' in candidate ||
    'accountInclude' in candidate ||
    'accountExclude' in candidate ||
    'accountRequired' in candidate ||
    'signature' in candidate
  ) {
    return false
  }
  if ('accounts' in candidate && Array.isArray(candidate.accounts)) {
    return false
  }
  return true
}

const buildTransactionClause = (
  clause: Omit<ShredsFilterShorthand, 'accounts'>,
): NonNullable<ShredsRequest['transactions']>[string] | undefined => {
  const resolvedVote =
    clause.vote !== undefined
      ? clause.vote
      : clause.excludeVotes === true
        ? false
        : undefined
  const hasPredicate =
    resolvedVote !== undefined ||
    Boolean(clause.accountInclude && clause.accountInclude.length > 0) ||
    Boolean(clause.accountExclude && clause.accountExclude.length > 0) ||
    Boolean(clause.accountRequired && clause.accountRequired.length > 0) ||
    clause.signature !== undefined

  if (!hasPredicate) return undefined
  return {
    ...(resolvedVote !== undefined ? { vote: resolvedVote } : {}),
    ...(clause.accountInclude && clause.accountInclude.length > 0
      ? { accountInclude: [...clause.accountInclude] }
      : {}),
    ...(clause.accountExclude && clause.accountExclude.length > 0
      ? { accountExclude: [...clause.accountExclude] }
      : {}),
    ...(clause.accountRequired && clause.accountRequired.length > 0
      ? { accountRequired: [...clause.accountRequired] }
      : {}),
    ...(clause.signature !== undefined ? { signature: clause.signature } : {}),
  }
}

/** Normalizes a `ShredsFilterInput` into a wire-ready `ShredsRequest`. */
export const toShredsRequest = (input?: ShredsFilterInput): ShredsRequest => {
  if (!input) return {}
  if (isRawShredsRequest(input)) return input

  const request: ShredsRequest = {}
  if (input.accounts && input.accounts.length > 0) {
    request.accounts = {
      default: { account: [...input.accounts] },
    }
  }
  const txClause = buildTransactionClause(input)
  if (txClause) {
    request.transactions = {
      default: txClause,
    }
  }
  return request
}

/** Ergonomic builders for server-side Shreds filters (usable across gRPC and QUIC). */
export const shredsFilter = {
  /** Strips consensus `Vote1111...` transactions and empty tick frames on the server. */
  nonVote(): ShredsRequest {
    return {
      transactions: {
        nonVote: { vote: false },
      },
    }
  },

  /**
   * Matches transactions referencing ANY of `addresses`, excluding consensus votes by default.
   */
  forAccounts(
    addresses: readonly string[],
    options: {
      excludeVotes?: boolean
      accountExclude?: readonly string[]
      accountRequired?: readonly string[]
    } = {},
  ): ShredsRequest {
    const excludeVotes = options.excludeVotes ?? true
    return {
      transactions: {
        target: {
          ...(excludeVotes ? { vote: false } : {}),
          accountInclude: [...addresses],
          ...(options.accountExclude
            ? { accountExclude: [...options.accountExclude] }
            : {}),
          ...(options.accountRequired
            ? { accountRequired: [...options.accountRequired] }
            : {}),
        },
      },
    }
  },

  /** Builds a named transaction filter clause (returns `{}` when no active predicate is set). */
  transactions(
    clause: Omit<ShredsFilterShorthand, 'accounts'>,
    name = 'default',
  ): ShredsRequest {
    const built = buildTransactionClause(clause)
    if (!built) return {}
    return {
      transactions: {
        [name]: built,
      },
    }
  },
}
