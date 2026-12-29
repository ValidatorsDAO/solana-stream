import type { ShredsRequest } from './subscribe-shreds'

/**
 * Ergonomic server-side filter shorthand accepted by both `subscribeShreds` (gRPC)
 * and `subscribeShredsQuic` (QUIC).
 */
export interface ShredsFilterShorthand {
  /** Exclude consensus `Vote1111...` transactions on the server (`vote: false`). */
  excludeVotes?: boolean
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
  const hasTxClause =
    input.excludeVotes !== undefined ||
    (input.accountInclude && input.accountInclude.length > 0) ||
    (input.accountExclude && input.accountExclude.length > 0) ||
    (input.accountRequired && input.accountRequired.length > 0) ||
    input.signature !== undefined

  if (hasTxClause) {
    request.transactions = {
      default: {
        ...(input.excludeVotes !== undefined
          ? { vote: !input.excludeVotes }
          : {}),
        ...(input.accountInclude ? { accountInclude: [...input.accountInclude] } : {}),
        ...(input.accountExclude ? { accountExclude: [...input.accountExclude] } : {}),
        ...(input.accountRequired ? { accountRequired: [...input.accountRequired] } : {}),
        ...(input.signature !== undefined ? { signature: input.signature } : {}),
      },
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

  /** Builds a named transaction filter clause. */
  transactions(
    clause: Omit<ShredsFilterShorthand, 'accounts'>,
    name = 'default',
  ): ShredsRequest {
    return {
      transactions: {
        [name]: {
          ...(clause.excludeVotes !== undefined
            ? { vote: !clause.excludeVotes }
            : {}),
          ...(clause.accountInclude
            ? { accountInclude: [...clause.accountInclude] }
            : {}),
          ...(clause.accountExclude
            ? { accountExclude: [...clause.accountExclude] }
            : {}),
          ...(clause.accountRequired
            ? { accountRequired: [...clause.accountRequired] }
            : {}),
          ...(clause.signature !== undefined
            ? { signature: clause.signature }
            : {}),
        },
      },
    }
  },
}
