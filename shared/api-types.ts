/**
 * Shared API types between frontend and backend.
 * These define the contract for API request/response shapes.
 */

// -- Generic API response wrapper --
export interface ApiSuccessResponse<T> {
  success: true;
  data: T;
}

export interface ApiErrorResponse {
  success: false;
  error: string;
}

export type ApiResponse<T> = ApiSuccessResponse<T> | ApiErrorResponse;

// -- Auth --
export interface AuthTokens {
  accessToken: string;
  refreshToken: string;
}

export interface LoginRequest {
  email: string;
  password: string;
}

export interface RegisterRequest {
  email: string;
  name: string;
  password: string;
}

export interface AuthResponse extends AuthTokens {
  user: UserProfile;
}

// -- User --
export type PlanTier = 'free' | 'pro' | 'team';

export interface UserProfile {
  _id: string;
  email: string;
  name: string;
  plan: PlanTier;
  avatarUrl?: string;
  githubId?: string;
  createdAt: string;
}

// -- Endpoints --
export type WebhookProvider = 'stripe' | 'github' | 'twilio' | 'shopify' | 'custom';

export interface Endpoint {
  _id: string;
  userId: string;
  slug: string;
  label: string;
  provider: WebhookProvider;
  isActive: boolean;
  createdAt: string;
}

export interface CreateEndpointRequest {
  label: string;
  provider: WebhookProvider;
}

// -- Webhooks --
export interface WebhookEvent {
  _id: string;
  endpointId: string;
  userId: string;
  method: string;
  path: string;
  headers: Record<string, string>;
  body: unknown;
  query: Record<string, string>;
  contentType: string;
  sourceIp: string;
  provider: WebhookProvider;
  eventType?: string;
  receivedAt: string;
  expiresAt: string;
}

// -- Replay --
export interface ReplayRequest {
  targetUrl: string;
}

export interface ReplayResponse {
  status: number;
  headers: Record<string, string>;
  body: unknown;
  durationMs: number;
}
